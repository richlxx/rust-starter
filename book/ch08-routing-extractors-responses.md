# 第 8 章 路由、提取器与响应

> **本章目标**
>
> - 分清 `FromRequestParts` 与 `FromRequest`，掌握提取器的执行顺序
> - 熟练使用 `State`、`Path`、`Query`、`Json` 提取器
> - 编写自定义提取器并构造统一的 JSON 错误响应
> - 掌握 `nest`、`merge`、`fallback`，并搭建 BookHub 项目骨架

本章对应代码：`code/snippets/ch08-extractors/` 与 `code/bookhub/`（tag `ch08`）。

---

## 8.1 提取器：两种 trait 与顺序规则

提取器（extractor）是 axum 从请求中取值的方式。所有提取器分两类：

| trait | 来源 | 是否消耗请求体 | 例子 |
|---|---|---|---|
| `FromRequestParts` | 请求的“部分”（方法、路径、头、扩展、状态） | 否 | `State`、`Path`、`Query`、`HeaderMap`、`Method`、自定义提取器 |
| `FromRequest` | 完整请求，**消耗请求体** | 是 | `Json`、`Form`、`String`、`Bytes`、`Request` |

这带来一条硬性规则：**`FromRequest` 类型的参数必须放在参数列表的最后一位**。请求体只能被读取一次，`Json` 之后不能再放其他消耗请求体的提取器；而 `FromRequestParts` 的提取器放在前面、顺序任意（但它们会按从左到右的顺序执行，自定义提取器如果依赖前一个提取器写入的 extensions，就要注意顺序）。

失败时的行为：提取失败会自动生成错误响应，无需 handler 操心。但不同提取器的默认错误响应格式不同——`Json` 解析失败返回 400/422 纯文本，`Path` 解析失败返回 400 纯文本。生产项目通常会自定义 `AppError` 或替换 `Json` 提取器来统一错误信封（第 13、20 章会处理）。

---

## 8.2 State：共享应用状态

真实应用需要把数据库连接池、Redis、配置共享给所有 handler。axum 的做法是由 `Router::with_state` 注入状态，handler 用 `State<T>` 提取：

```rust
#[derive(Clone, Default)]
pub struct AppState {
    books: Arc<Mutex<HashMap<u32, Book>>>,
}

pub fn app(state: AppState) -> Router {
    let api_v1 = Router::new()
        .route("/books", get(list_books).post(create_book))
        .route("/books/{id}", get(get_book))
        .with_state(state);

    Router::new()
        .route("/health", get(health))
        .nest("/api/v1", api_v1)
        .fallback(fallback)
}
```

```rust
async fn list_books(State(state): State<AppState>) -> Json<Vec<Book>> {
    let books = state.books.lock().expect("books mutex poisoned");
    // ...
}
```

要点：

- **`AppState` 必须实现 `Clone`，且克隆应该廉价**：axum 会在需要时为每个请求/路由克隆状态。实践中状态里放的是 `Arc` 化的资源（`PgPool`、`redis::ConnectionManager`、`Arc<Config>`），克隆只是引用计数 +1。第 8 章的示例用 `Arc<Mutex<HashMap>>` 模拟“数据库”；第 12 章会换成 `sqlx::PgPool`。
- `with_state(state)` 会固定路由器中的状态类型。同一路由器里的所有 handler 共享同一个状态类型。
- 如果某条路由不需要状态，也可以把无状态路由与带状态路由分开装配（`merge`）。本书 BookHub 让所有业务路由共享统一的 `AppState`，最简单也最一致。

> **提示**：不要往 `AppState` 里塞可变全局配置或请求级数据。请求级数据（当前用户、请求 ID）通过提取器或请求 extensions 传递（第 14 章）；会变化的状态放数据库或 Redis。

---

## 8.3 Path、Query 与 Json

### Path：路径参数

```rust
async fn get_book(State(state): State<AppState>, Path(id): Path<u32>) -> Response { ... }
```

`Path<T>` 的 `T` 既可以是单个类型（对应单个 `{param}`），也可以是元组（对应多个参数）：`Path<(u32, String)>`。解析失败（例如路径是 `abc` 而类型是 `u32`）自动返回 400。

### Query：查询字符串

```rust
#[derive(Debug, Deserialize)]
pub struct ListQuery {
    pub keyword: Option<String>,
    #[serde(default = "default_page")]
    pub page: u32,
}

fn default_page() -> u32 { 1 }

async fn list_books(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> Json<Vec<Book>> { ... }
```

`/api/v1/books?keyword=rust&page=2` 会被反序列化为 `ListQuery { keyword: Some("rust"), page: 2 }`。`keyword` 用 `Option` 表示可选，`page` 用 `serde(default = ...)` 在缺失时取默认值。查询参数解析失败同样自动返回 400。分页、排序、过滤参数会大量使用这种模式（第 15 章会规范化）。

### Json：请求体

```rust
#[derive(Debug, Deserialize)]
pub struct CreateBook {
    pub title: String,
    pub author: String,
}

async fn create_book(
    State(state): State<AppState>,
    ClientName(client): ClientName,
    Json(payload): Json<CreateBook>,
) -> Response { ... }
```

- `Json<T>` 作为提取器要求 `T: DeserializeOwned`，并且请求的 `content-type` 必须是 `application/json`（否则返回 415）。
- 它**必须放在参数列表最后**：上面的例子中 `State` 和 `ClientName` 都不消耗请求体，`Json` 在最后。
- 反序列化失败返回 400（JSON 语法错误）或 422（字段缺失/类型不对），响应体是纯文本。生产代码会在第 13 章通过自定义错误类型或 `Json` 包装提取器，把这些默认响应统一为错误信封。

---

## 8.4 自定义提取器

任何实现了 `FromRequestParts` 的类型都可以作为 handler 参数。比如我们希望每个接口都能知道调用方是谁（取自 `x-client-name` 请求头，缺省 `anonymous`）：

```rust
pub struct ClientName(pub String);

impl<S> FromRequestParts<S> for ClientName
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let name = parts
            .headers
            .get("x-client-name")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("anonymous");
        Ok(ClientName(name.to_owned()))
    }
}
```

- `Rejection` 是提取失败时返回的错误类型，必须实现 `IntoResponse`。这里读取请求头永远不会失败，用 `Infallible`（永不发生的错误）。
- 泛型参数 `S` 是从 `Router` 状态类型传来的状态，不需要时忽略即可。
- axum 0.8 的 `FromRequestParts` 使用原生 `async fn`（Rust 1.75+ 的 async fn in trait），不需要再写 `#[async_trait]`——如果你看到老代码里有 `#[async_trait]`，那是 axum 0.7 时代的写法。
- 这个提取器会在 handler 中先于 `Json` 执行，因为它在参数列表中位于 `Json` 之前、且不消耗请求体。

**这几个提取器以后会非常常见**：`AuthUser`（从 `Authorization: Bearer` 解析并校验 JWT，第 14 章）、`AdminUser`（在 `AuthUser` 基础上检查角色）、`RequestId`（读 `x-request-id` 扩展，第 10 章）。它们全都是 `FromRequestParts` 实现——把认证、鉴权做进提取器，是 axum 里最地道的权限写法。

---

## 8.5 响应与统一错误信封

前面已经见过几种响应写法，这里把它们组合起来构造“统一错误响应”：

```rust
fn error_response(status: StatusCode, code: &str, message: String) -> Response {
    (
        status,
        Json(serde_json::json!({
            "error": { "code": code, "message": message }
        })),
    )
        .into_response()
}

async fn get_book(State(state): State<AppState>, Path(id): Path<u32>) -> Response {
    let books = state.books.lock().expect("books mutex poisoned");
    match books.get(&id) {
        Some(book) => Json(book.clone()).into_response(),
        None => error_response(
            StatusCode::NOT_FOUND,
            "BOOK_NOT_FOUND",
            format!("图书 {id} 不存在"),
        ),
    }
}
```

- `(StatusCode, Json<Value>)` 是一个元组，实现了 `IntoResponse`，会自动设置状态码和 JSON 响应头。
- `.into_response()` 把任何 `IntoResponse` 类型擦除成统一的 `Response`，让 `match` 的不同分支返回同一类型。
- **手工写 `error_response(...)` 只是权宜之计**：当错误种类变多，每个 handler 都这么写会非常啰嗦。第 13 章会定义 `AppError` 枚举并实现 `IntoResponse`，handler 返回 `Result<Json<T>, AppError>`，用 `?` 传播错误即可。这里先手工写是为了让你看清枚举最终会被编译器生成什么。

`fallback` 用于统一处理未匹配的路由：

```rust
async fn fallback() -> Response {
    error_response(StatusCode::NOT_FOUND, "ROUTE_NOT_FOUND", "接口不存在".to_owned())
}

Router::new()
    .route("/health", get(health))
    .nest("/api/v1", api_v1)
    .fallback(fallback)
```

注意 `fallback` 只兜底 404（没有任何路由匹配）。路径匹配但方法不匹配时（例如 `DELETE /health`），axum 会返回 405，并且仍会带上 `Allow` 头说明支持的方法——这不需要你处理。

---

## 8.6 嵌套路由：nest 与 merge

- `Router::nest("/api/v1", api_v1)`：把子路由挂在某个前缀下，子路由里的路径写相对路径。适合按业务模块拆分路由（第 11 章会把 `books`、`loans`、`auth` 等各自变成路由器）。
- `Router::merge(other)`：把另一个路由器合并进来，路径保持原样。适合“受保护路由”和“公开路由”分开装配（第 10、14 章会用 `merge` 把需要鉴权的路由合并到主路由）。

两者可以混用：每个业务模块用 `nest("/api/v1", module::routes(state))` 挂载。注意，被 `nest` 的路径不会自动补斜杠：`nest("/api/v1", ...)` 时，子路由 `/books` 对应的完整路径是 `/api/v1/books`。

---

## 8.7 BookHub 落地：项目骨架

从本章起，主线项目 `code/bookhub` 正式开始生长。第一块骨架只有三样东西：

```text
bookhub/
├── Cargo.toml
├── src/
│   ├── main.rs      # 启动：监听地址、serve
│   ├── lib.rs       # 暴露 build_router()，测试与 main 共用
│   └── routes.rs    # 路由装配；当前只有 /health/live
└── tests/
    └── health.rs    # oneshot 测试
```

`src/lib.rs`：

```rust
pub mod routes;

use axum::Router;

/// 构建 BookHub 的完整路由。
pub fn build_router() -> Router {
    routes::router()
}
```

`src/routes.rs` 先提供存活探针 `/health/live`（Kubernetes 等平台的 liveness probe 约定路径，第 22 章会用到）：

```rust
pub fn router() -> Router {
    Router::new().route("/health/live", get(live))
}

async fn live() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "service": "bookhub",
        "version": env!("CARGO_PKG_VERSION"),
    }))
}
```

从 `main.rs` 中把路由拆到 `lib.rs` 是本书 BookHub 的第一个架构决定：**`main` 只做装配，业务都在 library crate 里**。后续每章会逐步加入 `config`、`state`、`error`、`modules/<领域>` 等模块，而 `build_router` 将始终是测试与 `main` 的共同入口。

运行验证：

```bash
cargo test -p bookhub
cargo run -p bookhub &
curl -i http://127.0.0.1:3000/health/live
```

---

## 8.8 小结与练习

**小结**

- 提取器分 `FromRequestParts` 与 `FromRequest` 两类；后者消耗请求体，必须放在参数列表最后。
- `State<T>` 注入共享状态（克隆廉价）；`Path`/`Query`/`Json` 自动反序列化，失败自动报错。
- 自定义提取器实现 `FromRequestParts`，指定 `Rejection` 类型；认证/鉴权最适合做成提取器。
- `(StatusCode, Json<T>).into_response()` 组合响应；`fallback` 统一 404；`nest`/`merge` 组织路由。
- BookHub 骨架：`main` 只负责启动，`build_router` 同时服务运行与测试。

**练习**

1. 在 `ch08-extractors` 中新增 `PUT /api/v1/books/{id}`：接受 `Json<CreateBook>`，更新图书标题与作者，找不到返回 404 错误信封，成功返回更新后的图书。写两个测试。
2. 把 `ClientName` 改成“拒绝型”提取器：缺少 `x-client-name` 时返回 400 错误信封（提示：`Rejection` 不能再用 `Infallible`，可以自定义类型并实现 `IntoResponse`）。
3. 给 `bookhub` 增加 `GET /health/ready` 占位路由（先返回 `{"status":"ok","checks":{"database":"unknown","redis":"unknown"}}`），并写测试固定它的 JSON 结构。

下一章深入 Tokio 异步：任务、超时、取消、阻塞隔离，以及 BookHub 的优雅关闭。
