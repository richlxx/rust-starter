# 第 14 章 JWT 认证与 Refresh Token

> **本章目标**
>
> - 设计并实现 access + refresh 双令牌认证体系
> - 用 `jsonwebtoken` 签发与校验 JWT，理解需要校验的声明与常见安全坑
> - 用 Redis 存储不透明刷新令牌，实现一次性轮换与登出撤销
> - 编写 `AuthUser` / `AdminUser` 提取器，让 handler 签名自解释
> - 把 Redis 接入 `AppState` 与 `/health/ready`

本章对应代码：`code/bookhub/src/auth/`、`src/cache.rs`、`src/modules/users/`（tag `ch14`）。

---

## 14.1 为什么是双令牌

单用 JWT 做认证有两个矛盾的需求：

- **访问令牌**希望无状态：每个请求验签即可，不查存储，性能好——代价是**签发后无法主动作废**；
- **撤销**（登出、封号、设备丢失）需要服务端能立刻让令牌失效——这需要存储状态。

双令牌把两者分开：

| | Access Token（访问令牌） | Refresh Token（刷新令牌） |
|---|---|---|
| 格式 | JWT（HS256 签名，自包含） | 不透明随机字符串 |
| 生命周期 | 短，默认 **15 分钟** | 长，默认 **14 天** |
| 存储 | 服务端不存（无状态） | Redis：`auth:refresh:<token>` → `user_id`，带 TTL |
| 校验 | 验签 + 检查 `exp` | 查 Redis |
| 可撤销 | 否（等它过期） | 是（删除即可） |
| 用途 | 每次业务请求的 `Authorization: Bearer` | 只用于 `/auth/refresh` 换取新令牌对 |

完整流程：

```text
注册 / 登录 ──► 返回 { access_token(15m), refresh_token(14d) }
业务请求    ──► Authorization: Bearer <access_token>  ──► AuthUser 提取器验签
access 过期 ──► POST /auth/refresh { refresh_token }
               ──► 旧 refresh 被原子消费（一次性）
               ──► 返回新的一对令牌（轮换）
登出        ──► POST /auth/logout { refresh_token }   ──► 删除 Redis 记录
                 （access token 最多再存活 15 分钟）
```

**轮换（rotation）** 是安全关键：每次刷新都换发新的 refresh token，旧的立即失效。这样即使用户的 refresh token 被窃取并使用，合法用户下一次刷新时会失败，系统能察觉异常。

---

## 14.2 JWT：签发与校验

### Claims 设计

```rust
#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub sub: Uuid,   // 用户 ID
    pub role: String, // member / admin
    pub typ: String,  // 固定 "access"
    pub iat: i64,
    pub exp: i64,
}
```

- `sub`、`iat`、`exp` 是 JWT 标准声明；`role` 是自定义声明，避免每次请求查库拿角色（代价：角色变更后最长 15 分钟才生效，这对绝大多数场景可接受；管理员撤销权限需要立即生效时，可以在第 19 章的中间件里加一次校验）；
- `typ` 自定义声明用来区分令牌类型。虽然 refresh token 不是 JWT，但把类型写进 claims 是一个好习惯：防止未来引入其他 JWT（比如一次性重置密码令牌、邀请令牌）被误当作 access token 使用。

### 签发与校验代码

```rust
use chrono::{Duration, Utc};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};

pub fn encode_access_token(auth: &AuthSection, user_id: Uuid, role: &str) -> Result<String, AppError> {
    let now = Utc::now();
    let claims = Claims {
        sub: user_id,
        role: role.to_owned(),
        typ: TOKEN_TYPE.to_owned(),
        iat: now.timestamp(),
        exp: (now + Duration::minutes(auth.access_token_ttl_minutes)).timestamp(),
    };
    let encoding_key = EncodingKey::from_secret(auth.jwt_secret.as_bytes())
        .map_err(|err| AppError::Internal(anyhow::anyhow!("JWT 签名密钥无效: {err}")))?;
    encode(&Header::default(), &claims, &encoding_key)
        .map_err(|err| AppError::Internal(anyhow::anyhow!("签发访问令牌失败: {err}")))
}

pub fn decode_access_token(auth: &AuthSection, token: &str) -> Result<Claims, AppError> {
    let validation = Validation {
        algorithms: vec![Algorithm::HS256],
        ..Validation::default() // 校验 exp
    };
    let decoding_key = DecodingKey::from_secret(auth.jwt_secret.as_bytes())
        .map_err(|err| AppError::Internal(anyhow::anyhow!("JWT 校验密钥无效: {err}")))?;
    let data = decode::<Claims>(token, &decoding_key, &validation)
        .map_err(|_| AppError::unauthorized("INVALID_TOKEN", "访问令牌无效或已过期"))?;
    if data.claims.typ != TOKEN_TYPE {
        return Err(AppError::unauthorized("INVALID_TOKEN", "令牌类型不正确"));
    }
    Ok(data.claims)
}
```

要点：

- **算法固定为 HS256**：`Validation` 里显式限定算法，拒绝 `alg: none` 或把公钥当 HMAC 密钥的算法混淆攻击。`Validation::default()` 默认要求 `exp` 声明存在且未过期，并允许 60 秒时钟偏差；
- **`jsonwebtoken` 12 的变化**：`EncodingKey::from_secret` / `DecodingKey::from_secret` 现在返回 `Result`（密钥校验），并且加密后端由 feature 选择——启用 `rust_crypto` feature 即可使用纯 Rust 实现（工作区 `Cargo.toml` 中 `jsonwebtoken = { version = "12", features = ["rust_crypto"] }`）。网上 9.x 的示例没有 `?` 处理，直接照抄会编译失败；
- **校验失败一律 401 `INVALID_TOKEN`**：过期、签名错误、格式错误对外不区分细节（内部日志可区分），避免给攻击者反馈；
- 密钥来自配置 `[auth].jwt_secret`，第 11 章的 `validate()` 强制至少 32 字节；生产环境用环境变量注入（第 21、22 章继续加固）。

---

## 14.3 刷新令牌：Redis + 原子轮换

### 令牌生成

```rust
/// 生成 64 位十六进制的不透明刷新令牌。
pub fn generate_refresh_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}
```

两个 UUID v4 拼接，各 122 位随机性，不携带任何用户信息。生产项目也可以直接用 `rand` 生成 32 字节再 hex 编码，本质相同。（`uuid` 的 v4 底层用系统随机源。）

### 存储与消费

```rust
const KEY_PREFIX: &str = "auth:refresh:";

pub async fn store(redis: &ConnectionManager, token: &str, user_id: Uuid, ttl_secs: u64) -> Result<(), AppError> {
    let mut conn = redis.clone();
    let _: () = conn
        .set_ex(key(token), user_id.to_string(), ttl_secs)
        .await
        .map_err(redis_error("写入刷新令牌失败"))?;
    Ok(())
}

/// 原子地取出并删除刷新令牌（Redis GETDEL）：保证同一令牌只能被兑换一次。
pub async fn consume(redis: &ConnectionManager, token: &str) -> Result<Option<Uuid>, AppError> {
    let mut conn = redis.clone();
    let value: Option<String> = redis::cmd("GETDEL")
        .arg(key(token))
        .query_async(&mut conn)
        .await
        .map_err(redis_error("读取刷新令牌失败"))?;
    Ok(value.and_then(|raw| raw.parse::<Uuid>().ok()))
}
```

- **Key 命名规范**：`auth:refresh:<token>`，按业务域加前缀，便于排查、统计与清理（第 18 章的缓存、限流键会继续用 `模块:对象:标识` 的约定）；
- **TTL 来自配置**：`refresh_token_ttl_days * 86400`，令牌到期自动消失；
- **`GETDEL` 的原子性**：如果写成 `GET` 再 `DEL`，两个并发刷新请求可能同时读到同一个用户 ID，各自签发新的令牌对。`GETDEL`（Redis 6.2+）在同一条命令里完成读取与删除，只有一个赢家，另一个得到 `None` → 401 `INVALID_REFRESH_TOKEN`。这正是“轮换”能成立的基础；
- 用 `redis::cmd("GETDEL")` 而不是 `AsyncCommands` 的封装，是因为部分封装版本不一定暴露该命令；命令式 API 直接对应 Redis 命令，可读性也好。

> **进阶**：Redis 里的值目前是明文 `user_id`。如果担心 Redis 快照/备份泄露，可以存刷新令牌的哈希（如 SHA-256）作为 key 或 value——即使拿到 Redis 数据也无法反推出可用令牌。登录时用户拿到的仍是原令牌。本书为保持依赖精简未引入哈希，第 21 章安全加固会再次列出这个选项。

### 撤销

```rust
/// 撤销刷新令牌（登出）；令牌不存在也视为成功（幂等）。
pub async fn revoke(redis: &ConnectionManager, token: &str) -> Result<(), AppError> {
    let mut conn = redis.clone();
    let _: () = conn
        .del(key(token))
        .await
        .map_err(redis_error("删除刷新令牌失败"))?;
    Ok(())
}
```

---

## 14.4 登录、刷新与登出

在 `modules/users/service.rs` 中：

```rust
pub async fn login(state: &AppState, payload: LoginRequest) -> Result<TokenResponse, AppError> {
    let user = authenticate(&state.db, payload).await?;
    issue_tokens(state, &user).await
}

pub async fn refresh_tokens(state: &AppState, payload: RefreshRequest) -> Result<TokenResponse, AppError> {
    payload.validate()?;
    let Some(user_id) = refresh::consume(&state.redis, &payload.refresh_token).await? else {
        return Err(AppError::unauthorized("INVALID_REFRESH_TOKEN", "刷新令牌无效或已过期"));
    };
    let user = repo::find_by_id(&state.db, user_id)
        .await?
        .filter(|user| user.status == "active")
        .ok_or_else(|| AppError::unauthorized("INVALID_REFRESH_TOKEN", "账号不可用"))?;
    issue_tokens(state, &user).await
}

pub async fn logout(state: &AppState, payload: RefreshRequest) -> Result<(), AppError> {
    payload.validate()?;
    refresh::revoke(&state.redis, &payload.refresh_token).await
}

async fn issue_tokens(state: &AppState, user: &User) -> Result<TokenResponse, AppError> {
    let auth = &state.config.auth;
    let access_token = jwt::encode_access_token(auth, user.id, &user.role)?;
    let refresh_token = refresh::generate_refresh_token();
    let ttl_secs = (auth.refresh_token_ttl_days * 24 * 60 * 60) as u64;
    refresh::store(&state.redis, &refresh_token, user.id, ttl_secs).await?;
    Ok(TokenResponse {
        access_token,
        refresh_token,
        token_type: "Bearer",
        expires_in: auth.access_token_ttl_minutes * 60,
        user: user.clone().into(),
    })
}
```

响应结构：

```json
{
  "access_token": "eyJhbGciOiJIUzI1NiIs...",
  "refresh_token": "8f3c...（64 位十六进制）",
  "token_type": "Bearer",
  "expires_in": 900,
  "user": { "id": "...", "username": "alice", "email": "...", "role": "member", "status": "active", "created_at": "..." }
}
```

- 刷新时会重新查库确认用户仍存在且 `active`——被封禁的账号即使持有未过期的 refresh token 也无法续期；
- 刷新令牌已消费但用户被禁用：返回 401，账号需重新启用（一个折中；也可以先查用户再消费，代价是禁用账号的令牌可以无限重放直到过期，所以先消费更安全）；
- `logout` 返回 `204 No Content`，幂等。

路由（`modules/users/routes.rs`）：

```rust
Router::new()
    .route("/auth/register", post(handler::register))
    .route("/auth/login", post(handler::login))
    .route("/auth/refresh", post(handler::refresh))
    .route("/auth/logout", post(handler::logout))
    .route("/users/me", get(handler::me))
```

---

## 14.5 提取器：把鉴权写进 handler 签名

```rust
/// 已认证用户：从 `Authorization: Bearer <access token>` 解析。
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: Uuid,
    pub role: String,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let token = bearer_token(parts).ok_or_else(|| {
            AppError::unauthorized("MISSING_TOKEN", "缺少 Authorization: Bearer 令牌")
        })?;
        let claims = jwt::decode_access_token(&state.config.auth, token)?;
        Ok(AuthUser { id: claims.sub, role: claims.role })
    }
}
```

`AdminUser` 在 `AuthUser` 之上检查角色：

```rust
impl FromRequestParts<AppState> for AdminUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let user = AuthUser::from_request_parts(parts, state).await?;
        if user.role != "admin" {
            return Err(AppError::forbidden("FORBIDDEN", "需要管理员权限"));
        }
        Ok(AdminUser(user))
    }
}
```

使用起来非常直观：

```rust
/// `GET /api/v1/users/me`：当前登录用户信息。
pub async fn me(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<UserResponse>, AppError> {
    let user = service::get_user(&state.db, auth.id).await?;
    Ok(Json(user.into()))
}
```

后续章节的管理员接口只需要在参数里写 `_admin: AdminUser`（`_` 前缀避免未使用变量警告）。几个设计点：

- **`Rejection = AppError`**：提取失败直接走统一错误信封（401/403），与业务错误格式一致；
- **提取器 vs 中间件**：鉴权需要把“当前用户”交给 handler，提取器把结果放进参数，类型系统保证 handler 必须声明它需要用户；中间件方案的 `Extension<AuthUser>` 拿不到编译期检查。中间件仍适合“记录审计日志”这类不需要把结果传给 handler 的横切逻辑（第 19 章）；
- **401 与 403 的区别**：没有/无效令牌 → 401（`MISSING_TOKEN` / `INVALID_TOKEN`），身份有效但权限不够 → 403（`FORBIDDEN`）；
- **`Bearer` 前缀**：`strip_prefix("Bearer ")` 区分大小写。RFC 7235 规定 scheme 大小写不敏感，严格的客户端都发 `Bearer`；如果要兼容其他写法可以再做不区分大小写的匹配。

---

## 14.6 Redis 接入 BookHub

`src/cache.rs` 负责连接管理：

```rust
use redis::aio::ConnectionManager;
use redis::Client;

pub async fn connect(url: &str) -> Result<ConnectionManager, redis::RedisError> {
    let client = Client::open(url)?;
    client.get_connection_manager().await
}

pub async fn ping(redis: &ConnectionManager) -> Result<(), redis::RedisError> {
    let mut conn = redis.clone();
    redis::cmd("PING").query_async::<String>(&mut conn).await?;
    Ok(())
}
```

- `ConnectionManager` 自带自动重连、可廉价克隆、`Send + Sync`，直接放进 `AppState`（与 `PgPool` 一样）；
- `docker-compose.yml` 新增 `redis:8-alpine` 服务（带 `redis-cli ping` 健康检查）；
- `/health/ready` 现在同时检查数据库与 Redis，任一失败返回 503：

```rust
let db_ok = tokio::time::timeout(Duration::from_secs(2), db::ping(&state.db))
    .await.is_ok_and(|result| result.is_ok());
let redis_ok = tokio::time::timeout(Duration::from_secs(2), cache::ping(&state.redis))
    .await.is_ok_and(|result| result.is_ok());
let checks = json!({
    "database": if db_ok { "ok" } else { "error" },
    "redis": if redis_ok { "ok" } else { "error" },
});
```

`AppState` 现在是 `{ config, db, redis }`；测试辅助函数 `test_state()` / `test_state_with(pool)` 改为 `async`，连接真实的本地 Redis（所以运行测试前需要 `docker compose up -d postgres redis`）。CI（第 28 章）会用 service 容器提供两者。

---

## 14.7 BookHub 落地与测试

本章新增 / 修改：

| 文件 | 内容 |
|---|---|
| `src/auth/jwt.rs` | Claims、HS256 签发与校验 |
| `src/auth/refresh.rs` | 随机令牌生成、Redis 存储 / `GETDEL` 消费 / 撤销 |
| `src/auth/extract.rs` | `AuthUser`、`AdminUser` 提取器 |
| `src/cache.rs` | Redis `connect` / `ping` |
| `src/modules/users/*` | `login` 改为签发令牌；新增 `refresh` / `logout` / `me` |
| `src/routes.rs`、`src/state.rs`、`src/main.rs` | Redis 接入、ready 检查、`AppState` 扩展 |
| `docker-compose.yml` | 新增 Redis 服务 |
| `tests/auth.rs` | 4 个认证集成测试 |
| `tests/users.rs` | 登录响应断言更新为 `TokenResponse` |

手动验证完整流程：

```bash
curl -s -X POST http://127.0.0.1:3000/api/v1/auth/register \
  -H 'content-type: application/json' \
  -d '{"username":"alice","email":"alice@example.com","password":"password123"}'

TOKENS=$(curl -s -X POST http://127.0.0.1:3000/api/v1/auth/login \
  -H 'content-type: application/json' \
  -d '{"identifier":"alice","password":"password123"}')
ACCESS=$(echo "$TOKENS" | python3 -c 'import sys,json; print(json.load(sys.stdin)["access_token"])')
REFRESH=$(echo "$TOKENS" | python3 -c 'import sys,json; print(json.load(sys.stdin)["refresh_token"])')

curl -s http://127.0.0.1:3000/api/v1/users/me -H "authorization: Bearer $ACCESS"

# 刷新：旧 refresh 立即失效
curl -s -X POST http://127.0.0.1:3000/api/v1/auth/refresh \
  -H 'content-type: application/json' -d "{\"refresh_token\":\"$REFRESH\"}"

# 登出后 refresh 不可再用
curl -s -o /dev/null -w '%{http_code}\n' -X POST http://127.0.0.1:3000/api/v1/auth/logout \
  -H 'content-type: application/json' -d "{\"refresh_token\":\"$REFRESH\"}"
```

集成测试（`tests/auth.rs`）：

- 登录返回三段式 access token、64 位 refresh token、`Bearer` 类型、900 秒有效期与用户信息；
- `/users/me`：缺头 → 401 `MISSING_TOKEN`；乱码或篡改签名 → 401 `INVALID_TOKEN`；有效令牌 → 200 且不含密码字段；
- 刷新：得到新令牌对，旧 refresh 重放 → 401 `INVALID_REFRESH_TOKEN`；
- 登出：204，之后该 refresh 无法再刷新。

---

## 14.8 常见坑

1. **把 access token 存 Redis 做黑名单**：那就失去了无状态的意义。用“短有效期 + 可撤销 refresh”控制风险窗口；需要更强撤销能力时再引入 token 版本号（用户表加 `token_version`，JWT 里带版本并在提取器查询缓存/数据库）。
2. **access token 有效期设得太长**（天/周级）：泄露后长时间有效。15 分钟左右是常见起点。
3. **refresh token 不轮换**：一旦泄露可无限续期。每次刷新必须消费旧令牌（`GETDEL`），不是“读出来校验后保留”。
4. **refresh token 用 JWT 表示且存长期有效**：无状态无法撤销。除非你把刷新令牌标记也存库，否则 refresh 就用不透明随机串 + 存储。
5. **不校验算法 / `typ`**：留下算法混淆、令牌类型混用的攻击面。
6. **`from_secret` 不处理 `Result`**（jsonwebtoken 12）或忘开 `rust_crypto`/`aws_lc_rs` feature：编译/运行报错。第 12 章起我们养成“读当前版本 API”的习惯很有用。
7. **登出后认为 access token 立即失效**：不会。它最多还能用到过期；对风险极高的操作（如改密码、删账号）应在提取器里额外校验用户状态或 token 版本。
8. **把密码写进 JWT claims**：JWT 载荷只是 Base64URL，任何人都能解码查看，永远不要放敏感信息。
9. **日志打印 `Authorization` 头或令牌**：结构化日志默认不记录请求头；自定义日志时注意脱敏。
10. **默认开发密钥进了生产**：第 11 章校验了长度，第 21 章会再加“生产环境禁止默认密钥”的检查。

---

## 14.9 小结与练习

**小结**

- 双令牌：短效无状态 JWT access + 长期可撤销不透明 refresh（Redis + TTL）。
- JWT claims 含 `sub`/`role`/`typ`/`iat`/`exp`；校验固定 HS256、校验 `exp` 与 `typ`；失败统一 401。
- 刷新令牌轮换靠 Redis `GETDEL` 原子消费；登出删除 refresh；禁用用户刷新时查库拒绝。
- `AuthUser` / `AdminUser` 提取器让 handler 参数即权限声明；`Rejection = AppError` 复用统一错误信封。
- `ConnectionManager` 进 `AppState`，`/health/ready` 同时检查数据库与 Redis。

**练习**

1. 给 `AuthUser` 提取器增加对“用户被禁用”的检查：查库确认状态（提示：权衡每请求一次查库的成本——可以只在 `AdminUser` 或敏感操作接口上做）。
2. 实现 `POST /api/v1/users/me/password`：需要 `AuthUser`，校验旧密码、更新新密码，并删除该用户的所有 refresh token（提示：需要维护用户 → 刷新令牌的索引，例如用 Redis Set `auth:refresh:user:<id>` 保存令牌列表）。
3. 写一个单元测试验证过期 token 被拒绝：用 `jsonwebtoken::encode` 直接签发一个 `exp` 在过去的 Claims，断言 `decode_access_token` 返回 `INVALID_TOKEN`。

下一章进入 BookHub 最大的业务域：作者、分类与图书目录，以及动态搜索、分页与封面上传。
