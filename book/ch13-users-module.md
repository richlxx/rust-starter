# 第 13 章 用户模块：注册、登录与密码安全

> **本章目标**
>
> - 按 handler / service / repo / dto / model 分层实现第一个完整业务模块
> - 用 `validator` 做字段校验，并输出字段级错误详情
> - 用 Argon2id 安全存储密码，理解 `spawn_blocking` 的必要性
> - 把数据库唯一约束冲突（23505）翻译成业务错误
> - 设计防用户枚举的登录失败响应

本章对应代码：`code/bookhub/src/modules/users/`、`tests/users.rs`（tag `ch13`）。

---

## 13.1 模块结构

第 11 章定下的分层约定，现在落到真实代码：

```text
src/modules/
├── mod.rs
└── users/
    ├── mod.rs        # 导出子模块
    ├── model.rs      # User：与 users 表一一对应（FromRow）
    ├── dto.rs        # RegisterRequest / LoginRequest / UserResponse + 校验注解
    ├── repo.rs       # insert / find_by_username_or_email / find_by_id
    ├── service.rs    # register / authenticate / hash_password / verify_password
    ├── handler.rs    # axum handler
    └── routes.rs     # POST /auth/register、POST /auth/login
```

`src/routes.rs` 中新增 `modules` 的挂载：

```rust
pub fn router(state: AppState) -> Router {
    let api_v1 = Router::new().merge(crate::modules::users::routes::router());

    Router::new()
        .route("/health/live", get(live))
        .route("/health/ready", get(ready))
        .nest("/api/v1", api_v1)
        // ...中间件层...
        .with_state(state)
}
```

用户模块的路由是 `Router<AppState>`，主路由 `nest("/api/v1", api_v1)` 之后统一 `with_state(state)`。后续每个业务模块都按同样的方式 `merge` 进来。

---

## 13.2 请求校验：validator

```rust
#[derive(Debug, Deserialize, Validate)]
pub struct RegisterRequest {
    #[validate(length(min = 3, max = 32, message = "用户名长度需在 3~32 之间"))]
    pub username: String,

    #[validate(email(message = "邮箱格式不正确"))]
    #[validate(length(max = 255, message = "邮箱过长"))]
    pub email: String,

    #[validate(length(min = 8, max = 72, message = "密码长度需在 8~72 之间"))]
    pub password: String,
}
```

在 service 中第一行调用 `payload.validate()?`：

- `validator` 返回 `ValidationErrors`；
- 第 11 章的 `AppError` 已经加了 `Validation(#[from] ValidationErrors)`，所以 `?` 会自动转换为 `AppError::Validation`，最终返回 400 + 字段级 `details`：

```json
{
  "error": {
    "code": "VALIDATION_ERROR",
    "message": "请求参数校验失败",
    "details": {
      "username": ["用户名长度需在 3~32 之间"],
      "email": ["邮箱格式不正确"],
      "password": ["密码长度需在 8~72 之间"]
    }
  }
}
```

除了注解校验，还有两件“规范化 + 业务校验”的事：

```rust
let username = payload.username.trim().to_lowercase();
let email = payload.email.trim().to_lowercase();
if !username.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
    return Err(AppError::bad_request(
        "INVALID_USERNAME",
        "用户名只能包含字母、数字和下划线",
    ));
}
```

- **统一转小写并去空白**：`Alice` 和 `alice` 视为同一个用户名，邮箱同理；配合数据库唯一约束后不会出现大小写重复账号。登录查询时用同样的规范化，所以用户输 `Alice` 或 `ALICE@Example.com` 都能登录。
- **字符集限制**：正则式的校验在代码里手写比引入 regex 依赖更直观；注意错误码用业务语义明确的 `INVALID_USERNAME`，而不是笼统的 `VALIDATION_ERROR`。

---

## 13.3 密码存储：Argon2id

### 为什么是 Argon2id

- **绝不能明文存储**，也**不能用 MD5/SHA-256** 这类为速度设计的哈希——GPU 每秒能算数十亿次；
- Argon2id 是密码哈希竞赛冠军、OWASP 推荐的密码存储算法：**内存困难 + CPU 困难**，抗 GPU/ASIC 暴力破解，且能抵抗侧信道；`argon2` crate 默认使用 Argon2id v19 与推荐参数（19 MiB 内存、2 次迭代），每次哈希耗时几十毫秒——对登录接口可接受，对攻击者意味着成本被放大；
- Argon2 的哈希结果是 **PHC 字符串**，自带算法、参数与随机盐：

```text
$argon2id$v=19$m=19456,t=2,p=1$<salt>$<hash>
```

盐是 `hash_password` 自动生成的随机值（`getrandom` feature 已默认启用），因此相同密码每次哈希结果都不同，彩虹表无效。

### argon2 0.6 的用法

```rust
use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};

// 哈希
let hash: String = Argon2::default()
    .hash_password(password.as_bytes())
    .map(|h| h.to_string())
    .map_err(|err| anyhow::anyhow!("密码哈希失败: {err}"))?;

// 校验：从 PHC 字符串里解析出算法参数与盐
let parsed = PasswordHash::new(&stored_hash)?;
let ok = Argon2::default().verify_password(input.as_bytes(), &parsed).is_ok();
```

> **注意**：argon2 0.6 与网上大量 0.5 时代的示例不同——`hash_password` 只接收密码字节，**不再传 `SaltString`**（随机盐自动生成）。`PasswordHash` 类型也移到了 `password_hash::phc` 模块下。看到 `SaltString::generate(&mut OsRng)` 的代码那是旧版本 API。

### 为什么必须 `spawn_blocking`

Argon2 一次哈希要算几十毫秒的 CPU 与内存，如果在 async handler 里直接同步调用，会**阻塞 Tokio 工作线程**（第 9 章）。所以哈希与校验都放进 `spawn_blocking`：

```rust
pub async fn hash_password(password: String) -> Result<String, AppError> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|hash| hash.to_string())
            .map_err(|err| anyhow::anyhow!("密码哈希失败: {err}"))
    })
    .await
    .map_err(|err| AppError::Internal(anyhow::anyhow!("密码哈希任务异常: {err}")))?
    .map_err(AppError::Internal)
}
```

`verify_password` 同理。校验时 `PasswordHash::new` 解析失败（比如数据库里的哈希损坏）返回 `false` 更安全——不要把解析错误泄露给登录者。

---

## 13.4 注册流程与唯一约束冲突

注册的核心就是一条带 `RETURNING *` 的插入：

```rust
pub async fn insert(pool: &PgPool, new_user: NewUser<'_>) -> Result<User, sqlx::Error> {
    sqlx::query_as::<_, User>(
        "INSERT INTO users (id, username, email, password_hash, role) \
         VALUES ($1, $2, $3, $4, $5) \
         RETURNING *",
    )
    .bind(new_user.id)
    .bind(new_user.username)
    .bind(new_user.email)
    .bind(new_user.password_hash)
    .bind(new_user.role)
    .fetch_one(pool)
    .await
}
```

- `id` 用 `Uuid::now_v7()` 在应用侧生成；`role` 默认 `member`（管理员只能通过后台/脚本授予，接口不允许注册成 admin）。
- **不要先 `SELECT` 查重再 `INSERT`**：两个并发请求可能同时通过检查，然后一个插入失败（或者更糟，如果数据库没有唯一约束就会产生重复数据）。正确做法是直接插入，由数据库唯一索引兜底，然后捕获冲突：

```rust
fn map_register_error(err: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db_err) = &err {
        if db_err.code().as_deref() == Some("23505") {
            return match db_err.constraint() {
                Some("users_username_key") => {
                    AppError::conflict("USERNAME_TAKEN", "用户名已被占用")
                }
                Some("users_email_key") => AppError::conflict("EMAIL_TAKEN", "邮箱已被注册"),
                _ => AppError::Database(err),
            };
        }
    }
    AppError::Database(err)
}
```

- `23505` 是 PostgreSQL 的 `unique_violation`；`db_err.constraint()` 给出具体违反的约束名（`users_username_key` / `users_email_key` 由迁移中的 `UNIQUE` 自动命名）。
- 映射到 409 Conflict，并带明确业务 code，前端可以把错误定位到具体输入框。
- 其它数据库错误走 `AppError::Database` → 500 + 日志，不泄露细节。

---

## 13.5 登录校验：不泄露账号是否存在

```rust
pub async fn authenticate(pool: &PgPool, payload: LoginRequest) -> Result<User, AppError> {
    payload.validate()?;
    let identifier = payload.identifier.trim().to_lowercase();

    let user = repo::find_by_username_or_email(pool, &identifier)
        .await?
        .ok_or_else(invalid_credentials)?;

    if user.status != "active" {
        return Err(AppError::forbidden("USER_DISABLED", "账号已被禁用"));
    }
    if !verify_password(payload.password, user.password_hash.clone()).await? {
        return Err(invalid_credentials());
    }
    Ok(user)
}

fn invalid_credentials() -> AppError {
    AppError::unauthorized("INVALID_CREDENTIALS", "用户名/邮箱或密码错误")
}
```

两个安全细节：

1. **用户不存在与密码错误返回完全相同的响应**（401 + `INVALID_CREDENTIALS`），避免攻击者通过响应差异枚举有效账号；
2. **被禁用的账号返回 403 `USER_DISABLED`**——这是产品上需要告知的状态，代价是透露了账号存在，属于可接受的权衡（注册接口本来就会暴露用户名占用）。

> **进阶：时间侧信道**。用户不存在时跳过了 Argon2 校验，响应会明显更快，攻击者仍可能通过耗时差异枚举账号。生产环境可以让“用户不存在”分支也做一次 dummy hash 校验来对齐耗时。本章代码保持简单，第 21 章安全加固会把这一点列进清单。

handler 层很薄，只做提取与包装：

```rust
pub async fn register(
    State(state): State<AppState>,
    Json(payload): Json<RegisterRequest>,
) -> Result<(StatusCode, Json<UserResponse>), AppError> {
    let user = service::register(&state.db, payload).await?;
    Ok((StatusCode::CREATED, Json(user.into())))
}

pub async fn login(
    State(state): State<AppState>,
    Json(payload): Json<LoginRequest>,
) -> Result<Json<UserResponse>, AppError> {
    let user = service::authenticate(&state.db, payload).await?;
    Ok(Json(user.into()))
}
```

> **注意**：本章的 `login` 只校验凭据并返回用户信息。第 14 章会把它替换为签发 access/refresh token 的完整登录接口——届时“返回用户信息”将只作为响应的一部分。

---

## 13.6 响应 DTO：不泄露敏感字段

`User`（model）里有 `password_hash`，数据库行结构**绝不能直接序列化给客户端**。`UserResponse` 显式列出允许暴露的字段：

```rust
#[derive(Debug, Serialize)]
pub struct UserResponse {
    pub id: Uuid,
    pub username: String,
    pub email: String,
    pub role: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

impl From<User> for UserResponse {
    fn from(user: User) -> Self {
        Self {
            id: user.id,
            username: user.username,
            email: user.email,
            role: user.role,
            status: user.status,
            created_at: user.created_at,
        }
    }
}
```

`From<User>` 让转换是显式且唯一的；新增字段时你必须在 `UserResponse` 里做一次“要不要暴露”的决定。测试 `register_creates_user_and_hashes_password` 也断言响应里没有 `password_hash`、`password` 字段。

---

## 13.7 BookHub 落地与测试

新增 / 修改文件：

| 文件 | 内容 |
|---|---|
| `src/modules/users/*` | 用户模块完整分层 |
| `src/modules/mod.rs` | 模块入口 |
| `src/routes.rs` | `nest("/api/v1", api_v1)`，合并用户模块 |
| `src/error.rs` | 增加 `Validation(#[from])`、`Database(#[from])` |
| `tests/users.rs` | 7 个集成测试（`#[sqlx::test]`） |

手动验证：

```bash
cargo run -p bookhub

curl -i -X POST http://127.0.0.1:3000/api/v1/auth/register \
  -H 'content-type: application/json' \
  -d '{"username":"Alice","email":"Alice@Example.com","password":"password123"}'

curl -i -X POST http://127.0.0.1:3000/api/v1/auth/login \
  -H 'content-type: application/json' \
  -d '{"identifier":"alice","password":"password123"}'
```

集成测试覆盖：

- 注册成功：201、用户名/邮箱被规范化、响应无密码字段、数据库里是 `$argon2id$` 哈希；
- 重复用户名 / 重复邮箱（大小写不同也算）：409 + 对应业务 code；
- 校验失败：400 + `details` 三个字段；
- 非法用户名字符：400 `INVALID_USERNAME`；
- 用户名或邮箱登录成功；
- 用户不存在与密码错误返回一致的 401 `INVALID_CREDENTIALS`；
- 被禁用用户登录返回 403 `USER_DISABLED`。

---

## 13.8 常见坑

1. **自己写密码加密算法或明文存储**：直接用 Argon2id，参数用库的默认值即可（默认即 OWASP 推荐方向）。
2. **在 async handler 里同步计算 Argon2**：登录高峰会把工作线程卡死。务必 `spawn_blocking`。
3. **先查重再插入**：并发竞态下仍会冲突。依赖唯一约束 + 捕获 23505。
4. **直接 `Json<User>` 返回 model**：泄露 `password_hash`，还可能泄露未来新增的内部字段。永远用专门的响应 DTO。
5. **登录失败区分“用户不存在”与“密码错误”**：帮攻击者做账号枚举。
6. **校验失败被当成 500**：`validator` 错误没映射到 `AppError`，或者 `?` 没有 `From` 实现。
7. **用户名/邮箱大小写不一致导致重复账号**：写入与查询都统一规范化。
8. **日志里打印请求体/密码**：不要把 `RegisterRequest`/`LoginRequest` 整体 `tracing::debug!(?payload)`；结构体应避免实现暴露密码的 `Debug`，或手工控制日志字段。

---

## 13.9 小结与练习

**小结**

- 业务模块固定分层：dto 校验、service 业务、repo SQL、handler HTTP；handler 不碰 SQL，repo 不做业务判断。
- `validator` + `AppError::Validation(#[from])` 一行 `?` 产出字段级 400 响应。
- 密码用 Argon2id（PHC 字符串自带随机盐与参数），哈希与校验都要 `spawn_blocking`。
- 唯一性交给数据库唯一索引，捕获 SQLSTATE `23505` + 约束名映射为 409 业务 code。
- 登录失败统一 `INVALID_CREDENTIALS`；响应使用独立 DTO，永不暴露 `password_hash`。

**练习**

1. 给 `users` 表加一个 `display_name` 列（新增迁移 `0002_user_display_name.sql`，给默认值），在注册时可选传入并体现在 `UserResponse` 中。注意旧迁移不能改。
2. 实现 `GET /api/v1/users/me` 的雏形：先接受查询参数 `?id=<uuid>` 返回用户信息（第 14 章会换成从 token 解析当前用户），写测试覆盖不存在返回 404。
3. 为“用户不存在”的登录分支增加 dummy Argon2 校验以对齐耗时（提示：可以先在 `tests` 里测一下两条路径耗时，再在 `authenticate` 中用 `verify_password` 对着一个固定的合法 PHC 哈希跑一次）。

下一章：JWT 认证与 Refresh Token，把登录升级为双令牌，并实现 `AuthUser`/`AdminUser` 提取器。
