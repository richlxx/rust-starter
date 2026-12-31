# 第 7 章 第一个 Axum 服务

> **本章目标**
>
> - 写出并运行第一个 axum 服务，理解从 `TcpListener` 到 `axum::serve` 的启动过程
> - 掌握 `Router`、路由注册与 axum 0.8 的路径语法
> - 理解 handler 的本质：参数是提取器，返回值是响应
> - 学会用 `tower::ServiceExt::oneshot` 在测试中直接调用路由

本章对应代码：`code/snippets/ch07-hello/`（tag `ch07`）。

---

## 7.1 从零开始：最小可运行服务

第 1 章提到，每个 package 可以同时有 library crate 和 binary crate。本章继续采用这个结构：`src/lib.rs` 定义路由与 handler，`src/main.rs` 只负责启动。这样做的直接好处是——集成测试可以直接调用 `app()`，不需要真的监听端口。

`Cargo.toml` 依赖：

```toml
[dependencies]
axum = "0.8"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
tokio = { version = "1", features = ["rt-multi-thread", "macros", "sync", "time", "net", "signal"] }

[dev-dependencies]
tower = { version = "0.5", features = ["util"] }
```

`src/lib.rs`：

```rust
use axum::Json;
use axum::Router;
use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use serde::Serialize;

#[derive(Serialize)]
struct Greeting {
    message: String,
}

/// 构建整个应用的路由。
/// 抽成函数后，`main` 与集成测试可以共用同一份路由定义。
pub fn app() -> Router {
    Router::new()
        .route("/", get(root))
        .route("/health", get(health))
        .route("/hello/{name}", get(hello))
        .route("/teapot", get(teapot))
}

async fn root() -> &'static str {
    "欢迎使用 BookHub API 的起步版本！"
}

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok" }))
}

async fn hello(Path(name): Path<String>) -> Json<Greeting> {
    Json(Greeting { message: format!("你好，{name}！") })
}

async fn teapot() -> impl IntoResponse {
    (StatusCode::IM_A_TEAPOT, "I'm a teapot")
}
```

`src/main.rs`：

```rust
use ch07_hello::app;

#[tokio::main]
async fn main() {
    let addr = "127.0.0.1:3000";
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| panic!("无法监听 {addr}: {e}"));
    println!("BookHub 起步服务已启动：http://{addr}");
    axum::serve(listener, app()).await.expect("服务器异常退出");
}
```

运行：

```bash
cargo run -p ch07-hello
```

另开一个终端用 curl 验证：

```bash
curl -i http://127.0.0.1:3000/
curl -i http://127.0.0.1:3000/health
curl -i http://127.0.0.1:3000/hello/Rust
curl -i http://127.0.0.1:3000/teapot
curl -i http://127.0.0.1:3000/not-exist
```

你会看到：

- `/` 返回纯文本，`content-type: text/plain; charset=utf-8`；
- `/health` 返回 JSON，`content-type: application/json`；
- `/hello/Rust` 返回 `{"message":"你好，Rust！"}`；
- `/teapot` 返回状态码 `418` 和文本 `I'm a teapot`；
- 未注册的路径返回 axum 默认的 `404 Not Found`（第 8 章会把它换成 JSON 错误信封）。

---

## 7.2 启动过程拆解

启动一个 axum 服务只需要三样东西：

1. **Tokio 运行时**：`#[tokio::main]` 把 `async fn main` 包装进多线程运行时。没有运行时，`.await` 和 `tokio::net::TcpListener` 都无从谈起（第 6 章）。
2. **监听套接字**：`TcpListener::bind(addr).await` 绑定地址并开始监听 TCP 连接。绑定失败（端口被占用、权限不足）会返回 `Err`，示例中直接 `panic` 给出明确信息——启动失败就应该快速退出。
3. **axum 服务**：`axum::serve(listener, app())` 接收 `TcpListener` 与 `Router`，内部用 hyper 处理 HTTP 协议：解析请求、交给 `Router` 匹配路由、把响应写回连接。

`axum::serve(...).await` 只有在服务器出错或收到关闭信号（第 9 章）时才会返回。与 C++ 常见的 `listen/accept` 手写事件循环相比，这些细节都被 axum 与 hyper 封装了；你需要关心的只有“路由长什么样”和“handler 做什么”。

---

## 7.3 Router 与路由

`Router` 是 axum 的路由表，核心 API 是 `route(path, method_router)`：

```rust
Router::new()
    .route("/", get(root))            // 只接受 GET
    .route("/health", get(health))
    .route("/books", get(list_books).post(create_book)) // 同一路径多个方法
```

- `get`、`post`、`put`、`delete`、`patch`、`head`、`options` 是 `routing` 模块提供的便捷函数，返回 `MethodRouter`，可以用 `.post(...)` 链式叠加其他方法。
- 也可以写 `any(handler)` 接收所有方法，或者用 `on(MethodFilter::GET, handler)` 更通用地组合。
- 路由匹配发生在 `Router` 内：先匹配路径，再匹配方法。路径存在但方法不匹配时返回 `405 Method Not Allowed`。

### axum 0.8 的路径参数语法

axum 0.8 使用 `{name}` 表示路径参数：

```rust
.route("/hello/{name}", get(hello))
```

handler 中用 `Path<String>` 提取。注意与旧版本的差异：axum 0.7 及更早使用 `:name` 语法，0.8 改成了 `{name}`（与 OpenAPI 路径模板一致）。如果你在网上看到 `/:id` 的旧示例，在 0.8 下会被当作字面量路径，导致 `Path` 提取失败。

多个路径参数同样写：`/authors/{author_id}/books/{book_id}`。通配符用 `{*rest}`（匹配剩余路径，包括斜杠）。

> **提示**：路由注册顺序不影响匹配优先级——axum 的底层匹配器会按“静态 > 参数 > 通配”的规则选出最具体的路由。但同一路径重复注册相同方法会在启动时 panic，建议在测试里覆盖全部路由。

---

## 7.4 Handler 的本质

一个 handler 就是一个**返回 Future 的普通函数**：

```rust
async fn hello(Path(name): Path<String>) -> Json<Greeting>
```

axum 把 handler 编译成一个 `Handler` trait 实现，规则只有两条：

1. **参数**：每个参数都必须实现提取器 trait——`FromRequestParts`（不消耗请求体，如 `Path`、`Query`、`State`、`HeaderMap`）或 `FromRequest`（消耗请求体，如 `Json`、`Form`、`String`）。
2. **返回值**：必须实现 `IntoResponse`，决定状态码、响应头和响应体。

### 常见的返回类型

| 返回类型 | 状态码 | 响应体 | Content-Type |
|---|---|---|---|
| `&'static str` / `String` | 200 | 文本 | `text/plain; charset=utf-8` |
| `Json<T>`（`T: Serialize`） | 200 | 序列化 JSON | `application/json` |
| `StatusCode` | 指定 | 空 | — |
| `(StatusCode, Json<T>)` | 指定 | JSON | `application/json` |
| `()` | 200 | 空 | — |
| `Result<T, E>`（`T`、`E` 都实现 `IntoResponse`） | 由 `T` 或 `E` 决定 | 由分支决定 | — |
| `impl IntoResponse` / `Response` | 自行构造 | 自行构造 | 自行构造 |

前四种是声明式写法：你描述“我要返回什么”，axum 负责把它变成 HTTP 响应。`Result<T, E>` 是后续错误处理的主角（第 13 章的 `AppError` 就实现了 `IntoResponse`）；`impl IntoResponse` 适合在函数内部用条件分支返回不同响应。

`Json<T>` 的 `T` 只需要实现 `Serialize` 即可作为响应；反过来，作为提取器时 `Json<T>` 要求 `T: DeserializeOwned`。

> **C++ 对照专栏**
>
> 如果你写过 Pistachio、Drogon 或 Boost.Beast：axum 的 handler 大致对应“路由注册的回调函数”，但有三点不同：
>
> 1. **返回类型驱动响应**：不需要手动 `resp.set_status(200); resp.set_content(json)`，返回 `Json<T>` 就自动设置 JSON 头。
> 2. **提取器取代手动解析**：`Path<String>`、`Json<CreateBook>` 声明在函数签名里，解析与反序列化失败的响应自动生成；不需要手写 `request.get_body()` + `from_json`。
> 3. **编译期检查**：handler 参数顺序不对（把 `Json` 放在 `State` 前面）、返回类型没实现 `IntoResponse`，都是编译错误而不是运行时 500。

---

## 7.5 用 `oneshot` 测试路由

`axum::serve` 需要真实网络端口，但在单元/集成测试里，我们可以直接把一个 `Request` 交给 `Router`。`Router` 实现了 `tower::Service`，配合 `tower::ServiceExt::oneshot` 就能在内存里“发一次请求”：

```rust
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use ch07_hello::app;
use tower::ServiceExt;

#[tokio::test]
async fn health_returns_json() {
    let response = app()
        .oneshot(Request::builder().uri("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["status"], "ok");
}
```

运行测试：

```bash
cargo test -p ch07-hello
```

几个要点：

- `oneshot` 消耗 `Router` 自身，所以每个测试重新调用 `app()`；真实测试中通常会封装一个 `send(request)` 辅助函数（第 24 章会系统讨论测试策略）。
- 响应体是流式的，用 `axum::body::to_bytes(body, limit)` 读成字节；`usize::MAX` 在不关心大小限制的测试里可用。
- 这个方式同时覆盖了路由匹配、提取器、handler、`IntoResponse`，比直接调用 `hello()` 函数更接近真实行为——它在测试中走的是“完整的 axum 请求处理链路”，只是没有 TCP。

---

## 7.6 小结与练习

**小结**

- axum 服务 = Tokio 运行时 + `TcpListener` + `axum::serve(listener, router)`。
- `Router::route(path, get(handler).post(handler2))` 注册路径与方法；axum 0.8 的路径参数写作 `{name}`。
- handler 的参数是提取器（`FromRequestParts` / `FromRequest`），返回值实现 `IntoResponse`；`Json<T>`、`(StatusCode, Json<T>)`、`Result<T, E>` 是常用返回类型。
- 测试路由用 `tower::ServiceExt::oneshot`，不需要监听端口。

**练习**

1. 给 `ch07-hello` 增加一个路由 `GET /hello/{name}/age/{age}`，返回 `{"message": "...", "age": 18}`，`age` 解析为 `u32`；写测试验证正常路径与非法年龄的响应（提示：先看看 axum 对非法 `Path<u32>` 默认返回什么状态码）。
2. 增加路由 `GET /square/{n}`：返回 JSON `{"result": n*n}`；再想一想：如果 `n` 是 `u64::MAX` 会怎样？这里应该用 `checked_mul` 返回什么状态码？
3. 在 `main.rs` 中把监听地址改为从环境变量 `BOOKHUB_ADDR` 读取，缺省 `127.0.0.1:3000`。

下一章我们将系统学习提取器与响应：如何共享状态、读取查询参数与 JSON 请求体、编写自定义提取器，并把 BookHub 的项目骨架搭起来。
