# 第 10 章 Tower 与中间件

> **本章目标**
>
> - 理解 Tower 的 `Service`/`Layer` 模型，明白 axum 为什么构建在它之上
> - 掌握 `from_fn`、`from_fn_with_state` 编写自定义中间件，以及短路响应
> - 记住 `Router::layer` 的顺序规则，并能用测试固定它
> - 熟悉 tower-http 常用层：RequestId、Trace、CORS、压缩、超时、请求体限制
> - 为 BookHub 装配生产级中间件栈

本章对应代码：`code/snippets/ch10-layers/` 与 `code/bookhub/src/routes.rs`（tag `ch10`）。

---

## 10.1 Tower 的心智模型：Service 与 Layer

Tower 是 Rust 异步生态的中间件抽象库，只有两个核心概念：

```rust
pub trait Service<Request> {
    type Response;
    type Error;
    type Future: Future<Output = Result<Self::Response, Self::Error>>;
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>>;
    fn call(&mut self, req: Request) -> Self::Future;
}
```

- **Service**：接收一个请求，返回一个 Future，未来产出响应。可以理解为“可组合的请求处理器”——一个 handler 经 axum 包装后是 Service，一个 `Router` 本身也是 Service。
- **Layer**：`Layer<S>` 把 `S` 包装成新的 Service，即 `Service -> Service` 的变换。日志、超时、鉴权、限流都是 Layer：它们包在路由外面，在调用内层之前/之后插入逻辑。

```
请求 → [Layer A] → [Layer B] → [Layer C] → Router/Handler
响应 ← [Layer A] ← [Layer B] ← [Layer C] ←
```

这就是 axum “不自造抽象”的原因：任何实现了 Tower `Layer` 的中间件（包括 tower-http 全家桶和社区成千上万的 crate）都可以原样用在 axum 上。你看到的 `CompressionLayer`、`TraceLayer`、`CorsLayer` 都是普通的 Tower Layer。

---

## 10.2 在 axum 里写中间件

### `from_fn`：无状态中间件

```rust
use axum::extract::Request;
use axum::http::HeaderValue;
use axum::middleware::Next;
use axum::response::Response;

async fn add_powered_by(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert("x-powered-by", HeaderValue::from_static("bookhub-ch10"));
    response
}

Router::new()
    .route("/info", get(info))
    .layer(middleware::from_fn(add_powered_by))
```

- 函数签名固定为 `async fn(Request, Next) -> Response`（或 `Result<Response, E>`，`E` 可转换为响应）。
- `next.run(request).await` 调用下游并拿到响应；你可以在之前做事（读头、校验、计时开始）、之后做事（加头、记日志）。
- **短路**：不调用 `next.run` 直接返回响应即可（见下面的鉴权中间件）。

### `from_fn_with_state`：需要访问状态的中间件

中间件要读配置或共享资源时，用 `from_fn_with_state`，并把 `State<...>` 放在 `Request` 参数之前：

```rust
async fn require_api_key(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let provided = request.headers().get("x-api-key").and_then(|v| v.to_str().ok());
    if provided != Some(state.api_key.as_str()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": { "code": "UNAUTHORIZED", "message": "缺少或错误的 x-api-key" }
            })),
        )
            .into_response();
    }
    next.run(request).await
}

let protected = Router::new()
    .route("/secret", get(secret))
    .route_layer(middleware::from_fn_with_state(state.clone(), require_api_key));
```

注意 `route_layer` 与 `layer` 的区别：

| 方法 | 作用范围 | 是否作用于 404/405 |
|---|---|---|
| `Router::layer` | 该 Router 内所有已注册路由（含 fallback） | 是 |
| `Router::route_layer` | 只作用于**已匹配到的路由** | 否（未匹配路由不经过它） |

鉴权中间件应该用 `route_layer`（或直接挂到具体的受保护子路由上），否则未知路径也会先被要求鉴权，返回 401 而不是 404，造成语义混乱。

### 中间件还是提取器？

两者都能做“通用逻辑”，划分原则：

- **和具体 handler 强相关的、需要访问请求数据并产出值的**（当前用户、租户 ID、请求 ID）→ 提取器（第 8 章的 `ClientName`、第 14 章的 `AuthUser`）。提取器在类型系统里，handler 签名自解释，测试也方便。
- **横切关注点，对所有或整组路由统一生效的**（日志、请求 ID、CORS、压缩、超时、限流、审计）→ 中间件（Layer）。

例如认证：JWT 解析做成提取器 `AuthUser`，而“管理员写操作写审计日志”做成路由/中间件（第 19 章）。

---

## 10.3 顺序：洋葱模型

axum 文档给出一个经典示意图：

```text
请求
  |
  v
+----- layer_three -----+   ← 代码中最后添加的层，最先收到请求
| +---- layer_two ----+ |
| | +-- layer_one --+ | |
| | |               | | |
| | |    handler    | | |
| | |               | | |
| | +-- layer_one --+ | |
| +---- layer_two ----+ |
+----- layer_three -----+
  |
  v
响应
```

```rust
Router::new()
    .route("/", get(handler))
    .layer(layer_one)     // 最内层
    .layer(layer_two)
    .layer(layer_three)   // 最外层，最先接触请求
```

**记住一句话：代码中越往下的 `.layer()` 越靠外。**（这一点与 `ServiceBuilder` 相反，学时容易记混，最好用测试固定行为。）

由此得到一条经验：外层放“改动请求/响应最少的通用层”——超时、请求体限制、压缩、CORS；内层放“需要读取请求上下文”的层——需要 `x-request-id` 的日志层、需要请求扩展的审计层。`ch10-layers` 中的装配顺序是：

```rust
Router::new()
    .route("/health", get(health))
    .route("/info", get(info))
    .merge(protected)
    .layer(middleware::from_fn(add_powered_by))   // 最内层
    .layer(TraceLayer::new_for_http())
    .layer(PropagateRequestIdLayer::x_request_id())
    .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
    .layer(CorsLayer::new().allow_origin(Any).allow_methods(Any).allow_headers(Any))
    .layer(CompressionLayer::new())
    .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, Duration::from_secs(5)))
}
```

请求实际经过的顺序（从外到内）：`Timeout → Compression → CORS → SetRequestId → PropagateRequestId → Trace → add_powered_by → (受保护路由的 require_api_key) → handler`。这样 Trace 层拿到的请求已经带有 `x-request-id`，自定义层也能看到前面层写入的内容。

---

## 10.4 tower-http 常用层与超时/限制

| 层 | 作用 | 备注 |
|---|---|---|
| `SetRequestIdLayer` + `PropagateRequestIdLayer` | 没有 `x-request-id` 时生成 UUID，并写回响应头 | 已有请求头则沿用；`RequestId` 也会放入 extensions |
| `TraceLayer` | 基于 `tracing` 记录请求/响应日志与 span | 依赖 `tracing` feature；第 22 章会定制 span 字段 |
| `CorsLayer` | CORS 响应头与预检请求处理 | 生产环境应配置具体 origin，而不是 `Any`（第 21 章） |
| `CompressionLayer` | 按 `Accept-Encoding` 压缩响应体 | 需要 `compression-gzip` 等 feature |
| `TimeoutLayer` | 超时返回 408 | 用 `with_status_code` 自定义状态码；仅覆盖到响应头就绪，不包含流式响应体传输 |
| `DefaultBodyLimit`（axum） | 限制请求体大小 | 超过返回 413，默认 2MB；示例设为 1MB |
| `ServeDir`（`fs` feature） | 静态文件服务 | 第 15 章服务封面图片时会用到 |

关于 `TimeoutLayer`：它包裹的是 handler 返回响应的 Future。一旦超时，响应 Future 被丢弃——对应前面讲过的“取消”：handler 内的异步任务会在挂起点被取消。如果 handler 里做了分几步的写操作，需要考虑取消安全（第 9 章）。

> **提示**：`CorsLayer::allow_origin(Any)` 只适合本地开发。生产环境（尤其带 Cookie 认证时）必须显式列出允许的前端域名，并用 `allow_credentials(true)` 搭配精确 origin——浏览器不允许 `Any + credentials`。第 21 章安全加固会清理这一点。

---

## 10.5 BookHub 落地：装配中间件栈

本章把第 8 章的骨架升级为带完整全局中间件的 BookHub（`code/bookhub/src/routes.rs`）：

```rust
pub fn router() -> Router {
    Router::new()
        .route("/health/live", get(live))
        // Router::layer 后添加的层位于更外层（先接触请求）：
        // 请求顺序：BodyLimit → Timeout → Compression → CORS → SetRequestId → PropagateRequestId → Trace → handler
        .layer(TraceLayer::new_for_http())
        .layer(PropagateRequestIdLayer::x_request_id())
        .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        )
        .layer(CompressionLayer::new())
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(10),
        ))
        .layer(DefaultBodyLimit::max(1024 * 1024))
}
```

`main.rs` 同时接入 `tracing_subscriber::fmt()`（第 11 章会把日志、配置封装成独立模块）：启动日志改用 `tracing::info!`，Requests 经过 `TraceLayer` 时会自动记录请求与响应。

新增的集成测试 `tests/middleware.rs` 固定了两个行为：

- 没有带 `x-request-id` 的请求，响应会得到一个新生成的 UUID；
- 带了 `x-request-id: req-test-1` 的请求，响应原样带回它。

运行：

```bash
cargo test -p bookhub
cargo run -p bookhub
# 另开终端：
curl -i http://127.0.0.1:3000/health/live
```

观察响应头里的 `x-request-id`，以及服务端终端里由 `TraceLayer` 打印的请求日志。

---

## 10.6 常见坑

1. **层顺序写反**：想加日志却把 Trace 放在 RequestId 外层，日志里没有请求 ID；限流层放在鉴权外层，匿名请求也会消耗限额。用测试固定关键行为。
2. **对全路由用 `layer` 挂鉴权**：404 变成 401。鉴权用 `route_layer` 或挂在独立子路由上。
3. **中间件里读 body**：`Request` 的 body 只能被消耗一次，中间件读了，handler 的 `Json` 提取器就会失败。要读 body 需要用 `Request::into_parts()` + 重新构造，或者改用提取器/扩展传递。
4. **`from_fn_with_state` 的状态类型**：必须与 `Router` 的状态类型一致，否则编译报错（`State<T>` 类型不匹配）。
5. **CORS 预检被鉴权拦截**：浏览器 `OPTIONS` 预检不携带 `x-api-key` 等自定义头。鉴权中间件若直接返回 401，预检就失败。把 CORS 放在鉴权外层（如本例），让 `CorsLayer` 直接处理预检。
6. **`TimeoutLayer` 不能替代业务超时**：下游 HTTP 调用、数据库查询等仍应设置各自的超时并重试/降级（第 18、23 章）。
7. **双份中间件**：对同一 Router 既 `layer` 又在子路由 `route_layer` 相同逻辑，会导致重复执行；推荐全局层只挂一次，子路由只挂差异化的层。

---

## 10.7 小结与练习

**小结**

- Tower `Service` 是“请求 → Future<响应>”，`Layer` 是“Service → Service”；axum 的路由与中间件完全建立在 Tower 之上。
- `from_fn` / `from_fn_with_state` 写自定义中间件；`layer` 作用于全部（含 fallback），`route_layer` 只作用于已匹配路由。
- 洋葱模型：代码中越靠后的 `.layer()` 越靠外、越先接触请求。
- tower-http 覆盖 request-id、trace、CORS、压缩、超时、静态文件；`DefaultBodyLimit` 控制请求体大小。

**练习**

1. 给 `ch10-layers` 增加一个 `Version` 请求头检查中间件：若请求头 `x-api-version` 存在且不是 `1`，返回 400 错误信封；否则继续。思考它应该放在洋葱的哪一层。
2. 写一个测试证明 `route_layer` 不会作用于未匹配路由：给 `/secret` 加鉴权中间件后，请求 `/not-exist` 应得到 404 而不是 401。
3. 给 `bookhub` 的 `/health/live` 路由加一个只针对它的限流中间件（例如基于 `Arc<Mutex<HashMap<IpAddr, u32>>>` 的简易计数），并测试第二次请求返回 429。

第二部分到此结束：你已经掌握了 axum 的服务、路由、提取器、响应、异步与中间件。第三部分开始搭建 BookHub 的工程骨架与核心业务——配置、日志、错误、数据库、认证、图书与借阅。
