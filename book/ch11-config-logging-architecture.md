# 第 11 章 配置、日志与项目架构

> **本章目标**
>
> - 确定 BookHub 的分层架构与依赖方向，理解每层职责
> - 用 `config` crate 实现多来源、强类型、启动期校验的配置
> - 用 `tracing` 搭建结构化日志，理解 span 与 event
> - 用 `thiserror` + `IntoResponse` 建立统一错误体系与错误信封
> - 扩展 `AppState`，让 `main` 只做装配

本章对应代码：`code/bookhub/` 的 `config.rs`、`error.rs`、`telemetry.rs`、`state.rs`、`main.rs`（tag `ch11`）。

---

## 11.1 项目架构：从骨架到分层

第 10 章的 BookHub 只有 `lib.rs`、`routes.rs`、`main.rs`。本章加入四个基础设施模块：

```text
code/bookhub/
├── Cargo.toml
├── config/
│   └── default.toml          # 默认配置（dev）
├── src/
│   ├── main.rs               # 装配：初始化遥测 → 加载配置 → 构造状态 → 启动服务
│   ├── lib.rs                # 模块导出 + build_router()
│   ├── config.rs             # 强类型配置 + 启动期校验
│   ├── telemetry.rs          # tracing 初始化
│   ├── state.rs              # AppState（Arc 化的共享资源）
│   ├── error.rs              # AppError + IntoResponse + 错误信封
│   └── routes.rs             # 路由与全局中间件
└── tests/
    ├── common/mod.rs         # 测试公共 helper
    ├── health.rs
    └── middleware.rs
```

### 业务模块的分层约定

从第 13 章开始，每个业务领域（users、books、loans…）放在 `src/modules/<领域>/`，内部固定六个角色：

```text
modules/books/
├── mod.rs        # 模块导出
├── model.rs      # 数据库行结构（与表一一对应）
├── dto.rs        # 请求/响应结构 + validator 校验注解
├── repo.rs       # SQL 与数据库访问
├── service.rs    # 业务规则与事务边界
├── handler.rs    # axum handler：提取器 → 调 service → 响应
└── routes.rs     # 该模块的子路由
```

依赖方向严格单向：

```text
handler → service → repo → PostgreSQL
   ↓         ↓
  dto      model
```

- **handler 不碰 SQL**：只做参数提取、调用 service、包装响应。
- **repo 不含业务判断**：只执行查询与写入，不决定“能不能借”。
- **事务边界在 service**：一个业务用例一个事务；repo 的函数接收 `&mut PgConnection` / `&PgPool`，由 service 组合。
- **dto 与 model 分离**：数据库结构、API 契约、业务规则各自可以独立演进，不把 `FromRow` 的结构直接当 JSON 返回（防止泄露密码哈希等字段）。

这些约定会在后续章节的代码里反复出现。本章先把基础设施打牢。

---

## 11.2 配置管理

### 设计目标

1. **强类型**：配置启动时反序列化为 `AppConfig`，业务代码里没有 `env::var("...")` 散落；
2. **多来源有序覆盖**：默认文件 → 环境文件 → 环境变量；
3. **启动期校验**：配置错误让进程启动失败（fail fast），而不是运行到某个请求才爆炸；
4. **可测试**：加载函数可以显式指定目录与环境。

### 配置文件

`config/default.toml`：

```toml
[app]
host = "127.0.0.1"
port = 3000
env = "dev"

[database]
url = "postgres://bookhub:bookhub@localhost:5432/bookhub"
max_connections = 10

[redis]
url = "redis://127.0.0.1:6379"

[auth]
jwt_secret = "dev-only-secret-change-me-in-production-0123456789"
access_token_ttl_minutes = 15
refresh_token_ttl_days = 14

[loan]
max_active_loans = 5
loan_days = 30
max_renews = 1
daily_fine_cents = 100
reservation_hold_days = 3
```

`loan` 段就是业务规则的来源：最大同时借阅数、借期天数、最多续借次数、日罚金（分）、预约保留天数——第 16、17 章会用到。把它们放进配置而不是硬编码，测试和部署可以调整策略。

环境变量按 `BOOKHUB__<SECTION>__<KEY>` 覆盖（`config` crate 会把前缀与键名之间、段与键之间都以 `separator("__")` 连接——前缀 `BOOKHUB` 之后同样是双下划线）：

```bash
BOOKHUB__APP__PORT=4000 cargo run -p bookhub
BOOKHUB__DATABASE__URL=postgres://... docker compose up
```

> 注意：`BOOKHUB_ENV` 与 `BOOKHUB_CONFIG_DIR` 不是 `config` crate 的来源，而是代码里用 `std::env::var` 直接读取的，所以它们保持单下划线写法。

### 加载代码

```rust
impl AppConfig {
    pub fn load() -> Result<Self, ConfigError> {
        let env = std::env::var("BOOKHUB_ENV").unwrap_or_else(|_| "dev".to_owned());
        let dir = std::env::var("BOOKHUB_CONFIG_DIR").unwrap_or_else(|_| "config".to_owned());
        Self::load_from(&dir, &env)
    }

    pub fn load_from(dir: &str, env: &str) -> Result<Self, ConfigError> {
        let _ = dotenvy::dotenv();
        let base = PathBuf::from(dir);
        let raw = RawConfig::builder()
            .add_source(File::from(base.join("default.toml")))
            .add_source(File::from(base.join(format!("{env}.toml"))).required(false))
            .add_source(Environment::with_prefix("BOOKHUB").separator("__"))
            .build()?;
        let config: AppConfig = raw.try_deserialize()?;
        config.validate()?;
        Ok(config)
    }
}
```

- `dotenvy::dotenv()` 读取项目根目录的 `.env`（不存在则忽略），方便本地开发放密钥；
- `<env>.toml`（如 `prod.toml`）是可选的覆盖文件，`.required(false)` 表示不存在不报错；
- 环境变量优先级最高，适合容器/Kubernetes 注入；
- `try_deserialize` 之后调用 `validate()`，校验逻辑集中在 `validate` 方法里。

### 启动期校验规则

```rust
fn validate(&self) -> Result<(), ConfigError> {
    if self.app.port == 0 {
        return Err(ConfigError::Message("app.port 不能为 0".into()));
    }
    if self.auth.jwt_secret.len() < 32 {
        return Err(ConfigError::Message(
            "auth.jwt_secret 至少需要 32 字节（可用 openssl rand -hex 32 生成）".into(),
        ));
    }
    if self.auth.access_token_ttl_minutes <= 0 || self.auth.refresh_token_ttl_days <= 0 {
        return Err(ConfigError::Message("auth 令牌有效期必须为正数".into()));
    }
    if self.database.max_connections == 0 {
        return Err(ConfigError::Message("database.max_connections 必须大于 0".into()));
    }
    // ...
}
```

`default.toml` 里的 `jwt_secret` 只是为了开发方便；生产环境必须通过环境变量注入真实密钥。第 21、22 章会进一步加固密钥管理并检查生产环境是否仍在使用默认密钥。

> **提示**：`validate()` 里不要做需要网络或数据库的检查（那是 `ready` 探针/启动连接的职责，第 12 章）。配置校验只检查“这个配置本身是否自洽”。

---

## 11.3 日志与 tracing

### 用 `tracing` 而不是 `println!`

Rust 服务端的事实标准是 `tracing` 生态。与 `log` 相比，它多了**结构化字段**和 **span（作用域）**：

```rust
// 事件（event）：一条日志
tracing::info!(%addr, %env, "BookHub 已启动：http://{addr}/health/live");
tracing::error!(error = ?err, "internal server error");

// span：一段有上下文的执行区间，后续日志自动继承字段
let span = tracing::info_span!("process_request", request_id = %id, method = %method);
let _guard = span.enter();
```

`%` 表示用 `Display` 格式化，`?` 表示用 `Debug` 格式化；不带修饰符时按 `Value` 处理。日志库最终输出时，这些字段会成为键值对——这是结构化日志的基础：排查问题时可以按 `request_id`、`status`、`latency_ms` 过滤，而不是在文本里正则。

### 初始化

`src/telemetry.rs`：

```rust
use tracing_subscriber::EnvFilter;

pub fn init_telemetry() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("bookhub=debug,tower_http=debug"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}
```

- `RUST_LOG` 环境变量控制过滤级别与目标，例如 `RUST_LOG=bookhub=info,tower_http=debug,sqlx=warn`；
- 缺省的过滤规则在没设置 `RUST_LOG` 时生效；
- 第 22 章会把这里升级为“生产环境输出 JSON 日志”，并加入指标与链路。

第 10 章装配的 `TraceLayer` 会自动为每个请求创建 span 并记录方法、路径、状态码、耗时；初始化完 tracing 后，运行 `cargo run -p bookhub` 再发请求就能看到它的输出。

---

## 11.4 统一错误处理

第 8 章里我们手工写了 `error_response(...)`。现在把它系统化：所有可预期失败用一个枚举表示，handler 返回 `Result<T, AppError>`，`?` 传播，`IntoResponse` 统一渲染。

### AppError 枚举

```rust
#[derive(Debug, Error)]
pub enum AppError {
    /// 请求字段校验失败（400）
    #[error("请求参数校验失败")]
    Validation(ValidationErrors),

    /// 一般业务规则拒绝（400）
    #[error("{message}")]
    BadRequest { code: &'static str, message: String },

    /// 未认证（401）
    #[error("{message}")]
    Unauthorized { code: &'static str, message: String },

    /// 已认证但权限不足（403）
    #[error("{message}")]
    Forbidden { code: &'static str, message: String },

    /// 资源不存在（404）
    #[error("{0}")]
    NotFound(String),

    /// 与现有状态冲突（409）
    #[error("{message}")]
    Conflict { code: &'static str, message: String },

    /// 未预期的内部错误（500）
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}
```

设计要点：

- **变体对应 HTTP 语义类别**，每个变体带一个稳定的 `code` 字符串（模型层的业务错误码，如 `BOOK_NOT_FOUND`、`USERNAME_TAKEN`），客户端可以按 `code` 分支处理，而 `message` 是给人看的描述。`NotFound` 的 code 统一是 `NOT_FOUND`（第 13 章再把这种笼统的变体用于最简单场景，需要专门 code 时用 `Conflict`/`BadRequest` 等显式指定）。
- **`Internal(#[from] anyhow::Error)`**：`?` 会自动把任何 `anyhow::Error` 转成 500。数据库、Redis 等基础设施错误在 service 里用 `.context("...")?` 转成 `AppError::Internal`，保留完整上下文进日志，但不回传给客户端。
- `#[error(transparent)]` 表示 `Display` 直接透传内部错误的 `Display`——用于日志，不用于响应体。
- 便捷构造函数让调用处更短：`AppError::not_found(...)`、`AppError::conflict(...)`。

### IntoResponse：错误 → 响应

```rust
impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, code, message, details) = match self {
            AppError::Validation(errors) => (
                StatusCode::BAD_REQUEST,
                "VALIDATION_ERROR",
                "请求参数校验失败".to_owned(),
                Some(validation_details(&errors)),
            ),
            AppError::BadRequest { code, message } => (StatusCode::BAD_REQUEST, code, message, None),
            AppError::Unauthorized { code, message } => (StatusCode::UNAUTHORIZED, code, message, None),
            AppError::Forbidden { code, message } => (StatusCode::FORBIDDEN, code, message, None),
            AppError::NotFound(message) => (StatusCode::NOT_FOUND, "NOT_FOUND", message, None),
            AppError::Conflict { code, message } => (StatusCode::CONFLICT, code, message, None),
            AppError::Internal(err) => {
                tracing::error!(error = ?err, "internal server error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "INTERNAL_ERROR",
                    "服务器内部错误".to_owned(),
                    None,
                )
            }
        };

        let body = json!({
            "error": { "code": code, "message": message, "details": details }
        });
        (status, Json(body)).into_response()
    }
}
```

统一后的错误信封：

```json
{
  "error": {
    "code": "VALIDATION_ERROR",
    "message": "请求参数校验失败",
    "details": { "name": ["长度至少为 3"] }
  }
}
```

三个必须遵守的原则：

1. **内部错误不泄露**：`Internal` 的响应永远是“服务器内部错误”，真实原因（SQL 语句、连接串、路径）只进日志。测试 `internal_error_hides_details` 专门锁住这一点。
2. **校验错误给出字段级 details**：客户端表单可以直接把 `details` 映射到对应输入框。
3. **错误码稳定且可枚举**：同一个业务原因永远用同一个字符串 code，第 20 章会收敛一份错误码清单并接入 OpenAPI。

### 错误处理的边界

- **领域/可预期错误** → `AppError` 的明确变体，调用方（API 客户端）可以据此采取行动；
- **基础设施意外失败** → `anyhow::context(...)` → `AppError::Internal`，只记录日志；
- **程序 bug** → `panic!` / `assert!`（或者让它们自然 panic），不要用 `AppError` 包装。

---

## 11.5 AppState 与装配

```rust
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
}

impl AppState {
    pub fn new(config: AppConfig) -> Self {
        Self { config: Arc::new(config) }
    }
}
```

`AppState` 只包含廉价可克隆的资源引用。第 12 章会加入 `pub db: PgPool`，第 14 章会加入 Redis 客户端。

`main.rs` 的装配流程变得清晰：

```rust
#[tokio::main]
async fn main() {
    telemetry::init_telemetry();

    let config = match AppConfig::load() {
        Ok(config) => config,
        Err(err) => {
            eprintln!("加载配置失败：{err}");
            std::process::exit(1);
        }
    };
    let addr = config.addr();
    let env = config.app.env.clone();
    let state = AppState::new(config);

    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|e| panic!("无法监听 {addr}: {e}"));
    tracing::info!(%addr, %env, "BookHub 已启动：http://{addr}/health/live");

    axum::serve(listener, build_router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("服务器异常退出");
    tracing::info!("BookHub 已优雅退出");
}
```

`routes.rs` 中 `router(state: AppState)` 通过 `.with_state(state)` 把状态交给路由；`/health/live` 现在从配置里读取 `env` 字段返回，测试也相应更新：

```rust
async fn live(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "service": "bookhub",
        "version": env!("CARGO_PKG_VERSION"),
        "env": state.config.app.env,
    }))
}
```

集成测试通过 `tests/common/mod.rs` 的 `test_state()` 构造状态，测试不再依赖全局环境变量；`AppConfig` 的加载与校验在 `config.rs` 中有单元测试，`AppError` 的响应格式在 `error.rs` 中有单元测试。

---

## 11.6 常见坑

1. **配置在业务代码里随手 `env::var`**：散落各处、无法校验、无法测试。统一走 `AppConfig`。
2. **缺少配置时静默用默认值**：`unwrap_or` 让小问题拖到生产环境才爆。非必填项才给默认值，必填项让启动失败。
3. **把密钥或连接串写进日志**：`tracing::info!(?config)` 会把 `jwt_secret`、数据库密码全打出来。打印配置摘要时逐字段挑选，第 22 章会做敏感字段脱敏。
4. **错误响应泄露内部细节**：`err.to_string()` 直接进响应，客户端看到 `duplicate key value violates unique constraint "users_email_key"`。改成稳定的业务 code + 通用 message，细节进日志。
5. **所有错误都用 `anyhow`**：handler 里返回 `anyhow::Result` 会让业务错误全部变成 500，客户端无法区分“没找到”和“服务器挂了”。分类错误是 API 设计的一部分。
6. **`AppError::NotFound` 没有区分资源类型**：错误信息里写清楚是什么资源（“图书 42 不存在”），日志排查时省很多事。

---

## 11.7 小结与练习

**小结**

- 分层：`main` 装配，基础设施模块（config/state/error/telemetry/routes）在根，业务模块按 handler/service/repo/dto/model 组织，依赖单向。
- `config` crate 多源合并 + 强类型反序列化 + `validate()` 启动期校验；环境变量覆盖格式为 `BOOKHUB__SECTION__KEY`。
- `tracing` 用事件 + 字段 + span 输出结构化日志，`EnvFilter` 由 `RUST_LOG` 控制。
- `AppError` 用 `thiserror` 定义错误类别与业务 code，`IntoResponse` 统一输出错误信封；内部错误只进日志，不回传细节。
- `AppState` 只持有 `Arc` 化的共享资源，`Clone` 廉价。

**练习**

1. 给 `AppConfig` 增加一个 `server.request_timeout_secs` 配置项，并让 `routes.rs` 的 `TimeoutLayer` 使用它（替代硬编码的 10 秒）。添加一个测试验证默认值是 10。
2. 为 `AppError` 增加一个变体 `TooManyRequests { code, message }`（429），并写测试验证响应结构。
3. 在 `telemetry.rs` 中支持 `LOG_FORMAT=json` 时输出 JSON 日志（提示：`tracing_subscriber::fmt().json()` 需要 `tracing-subscriber` 的 `json` feature；先加 feature 再试）。

下一章进入数据库：Docker Compose 启动 PostgreSQL，用 SQLx 建表、迁移，并完成第一个查询。
