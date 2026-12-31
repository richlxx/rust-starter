# 第 26 章 安全加固：OWASP API Security 实战

安全不是某个「加密函数」，而是贯穿认证、授权、输入校验、资源限制、配置、依赖与运维的系统工程。BookHub 从第 11 章起就在持续积累安全实践：Argon2 密码哈希、JWT 短令牌 + Refresh Token 旋转、统一错误信封隐藏内部细节、JWT 管理员提取器、Redis 滑动窗口限流、请求体大小限制、上传文件魔数校验、幂等防止重复提交、参数化 SQL 防注入……

本章以 **OWASP API Security Top 10（2023）** 为框架，对 BookHub 做一次系统性安全审计，并补齐仍然缺失的关键控制：

- 收紧过于宽松的 CORS（从 `Any` 到配置化白名单）；
- 为所有响应添加浏览器安全响应头（`nosniff`、`X-Frame-Options`、CSP、Referrer-Policy、Permissions-Policy、生产 HSTS）；
- 修复登录接口的**计时侧信道**（用户不存在时也执行一次 Argon2 校验）；
- 在生产环境配置校验中拒绝默认开发 JWT 密钥与通配符 CORS；
- 增加安全契约测试与 `cargo-deny` 依赖审计配置；
- 给出一份可执行的安全检查清单与已知限制。

## 本章目标

- 理解 OWASP API Security Top 10（2023），并能对照 BookHub 每一项说出已有的控制与剩余风险
- 掌握认证与授权加固要点：防用户名枚举的计时均衡、JWT 算法白名单、对象级与功能级授权
- 掌握资源消耗防护：限流、超时、请求体限制、分页上限、幂等
- 实现安全响应头中间件与配置化 CORS 白名单
- 在生产配置校验中拦截危险默认值
- 了解依赖供应链安全工具：`cargo-audit`、`cargo-deny`、`Cargo.lock` 与最小特性
- 建立安全测试与上线前检查清单

## 本章对应代码

| 文件 | 变更 |
|---|---|
| `bookhub/src/security.rs` | 安全响应头中间件（API 严格 CSP / Swagger UI 放宽 CSP / 生产 HSTS） |
| `bookhub/src/routes.rs` | CORS 从 `Any` 改为配置化白名单 + 明确方法/请求头/暴露头；挂载安全中间件 |
| `bookhub/src/config.rs`、`config/default.toml` | 新增 `[cors] allowed_origins`；生产环境拒绝默认 JWT 密钥与通配符 CORS |
| `bookhub/src/modules/users/service.rs` | 登录失败路径计时均衡（用户不存在也验证占位哈希） |
| `bookhub/src/lib.rs` | 导出 `security` 模块 |
| `bookhub/tests/security.rs` | 安全响应头、Swagger CSP、生产 HSTS、CORS 白名单与预检测试 |
| `code/deny.toml` | `cargo-deny` 依赖审计配置（漏洞、许可证、来源、多版本） |

## 26.1 OWASP API Security Top 10 对照审计

| # | 风险 | BookHub 已有控制 | 本章补充 / 剩余风险 |
|---|---|---|---|
| API1 | **BOLA** 对象级授权失效 | 借阅/预约取消校验 `user_id == auth.id \|\| admin`；`/users/me/*` 只返回本人数据；管理员接口使用 `AdminUser` | 新增接口时坚持「按资源归属过滤」，不要只依赖「已登录」；写测试覆盖越权 403 |
| API2 | **Broken Authentication** 认证失效 | Argon2（`spawn_blocking`）、JWT HS256 算法白名单 + `typ=access`、15 分钟访问令牌、Refresh Token 一次性旋转 + Redis 撤销、登录统一 `INVALID_CREDENTIALS` | 用户不存在时执行占位哈希验证，消除计时枚举；生产禁止默认密钥 |
| API3 | **BOPLA** 对象属性级授权 | 请求 / 响应 DTO 分离，`UserResponse` 不含 `password_hash`；注册硬编码 `role = "member"`，普通用户无法自我提权 | 管理员新建资源接口继续显式校验角色；以后新增字段默认 `skip_serializing` 敏感字段 |
| API4 | **Unrestricted Resource Consumption** 资源消耗失控 | Redis Lua 限流（认证按 IP、业务按用户/IP）、2MB 请求体上限、10s 超时、分页 `page_size` 上限 50、封面上传 2MB + 魔数限制、数据库连接池上限 | 后台任务分批；生产考虑 SQL `statement_timeout`、网关层限流；见 26.4 |
| API5 | **BFLA** 功能级授权失效 | `AdminUser` 提取器统一校验 JWT 角色；管理员路由集中在 `/admin/*` 与写目录接口；测试覆盖 401/403 | 每次新增管理接口都必须带 `AdminUser`；OpenAPI 契约测试锁定接口清单 |
| API6 | **Unrestricted Access to Sensitive Business Flows** 敏感业务流程滥用 | 借阅/预约规则、幂等键防重复、限流、预约排队防刷 | 面向公网高价值接口可加设备指纹 / CAPTCHA / 行为风控；当前为教学项目未实现 |
| API7 | **SSRF** 服务端请求伪造 | BookHub 目前没有用户可控的出站 HTTP 请求；封面 URL 仅存本站路径 | 未来接入第三方服务时必须做目标域名白名单、禁止访问内网 IP；OTLP 端点等配置只来自运维环境变量 |
| API8 | **Security Misconfiguration** 安全配置错误 | 配置强类型校验、错误响应不泄露 SQL/路径、Redis/Postgres 仅本地 Compose | CORS 白名单、安全响应头、生产默认密钥与通配符拦截；生产隐藏 Swagger UI / `/metrics`；修改 Grafana 默认密码 |
| API9 | **Improper Inventory Management** 资产清单管理不当 | OpenAPI 文档与实际路由由 `tests/openapi.rs` 契约锁定；`/api/v1` 版本前缀；生产用 `--release` | 下线接口需同步删除文档与测试；定期审计开放端口与服务 |
| API10 | **Unsafe Consumption of APIs** 不安全的第三方 API 消费 | 目前无第三方业务 API；OTLP 导出不可用时只记录本地日志、不阻塞业务 | 未来消费第三方响应时按不可信输入处理：超时、大小上限、字段校验、TLS 校验 |

## 26.2 认证与账户安全

### 26.2.1 密码存储与校验

第 13 章的密码实现要点（已具备）：

- **Argon2id**（`argon2` crate 默认参数）加随机盐，内存/CPU 成本高，抗 GPU 暴力破解；
- **`spawn_blocking`**：Argon2 是 CPU/内存密集操作，放进阻塞线程池，避免占满 Tokio 异步工作线程；
- 密码长度限制 8~72（Argon2 对超长输入有截断/性能问题，72 是常见上限）；
- 密码哈希只在数据库与校验逻辑中使用，响应 DTO 永不含 `password_hash`。

### 26.2.2 登录计时侧信道与占位哈希

原先 `authenticate` 的实现：

```rust
let user = repo::find_by_username_or_email(pool, &identifier)
    .await?
    .ok_or_else(invalid_credentials)?;
if !verify_password(payload.password, user.password_hash.clone()).await? {
    return Err(invalid_credentials());
}
```

存在一个隐蔽问题：虽然「用户不存在」与「密码错误」返回完全相同的 JSON 错误，但**响应时间不同**——用户不存在时直接返回，耗时几毫秒（一次数据库查询）；密码错误时还要执行一次约 50~100ms 的 Argon2 校验。攻击者可以批量测时间，枚举出系统中存在的用户名。

修复方式（`src/modules/users/service.rs`）：

```rust
let Some(user) = repo::find_by_username_or_email(pool, &identifier).await? else {
    // 用户不存在时也执行一次 Argon2 校验，使响应耗时与“密码错误”路径接近，防止计时侧信道枚举用户名
    verify_password(payload.password, dummy_password_hash().to_owned()).await?;
    return Err(invalid_credentials());
};
```

```rust
fn dummy_password_hash() -> &'static str {
    static DUMMY_HASH: OnceLock<String> = OnceLock::new();
    DUMMY_HASH.get_or_init(|| {
        Argon2::default()
            .hash_password(b"timing-equalization-dummy-password")
            .expect("生成占位密码哈希失败")
            .to_string()
    })
}
```

- 占位哈希在进程内只生成一次（`OnceLock`），格式与真实哈希一致，`verify_password` 走完全相同的代码路径；
- 这不能保证纳秒级完全一致（数据库命中、网络抖动仍存在），但消除了数量级差异，使批量计时枚举不可行；
- 注意账号被禁用（`status != "active"`）分支仍在校验密码前返回 403 `USER_DISABLED`——这本身会暴露「该账号存在且被禁用」，若业务要求不泄露账号状态，可以改为校验密码后统一返回凭据错误；本书保留明确提示以便用户体验，实际产品需按威胁模型取舍。

### 26.2.3 JWT 与刷新令牌

`src/auth/jwt.rs` 的关键校验：

```rust
let validation = Validation {
    algorithms: vec![Algorithm::HS256], // 显式限定算法，防 alg=none / 算法混淆
    ..Validation::default()             // 校验 exp
};
...
if data.claims.typ != TOKEN_TYPE {
    return Err(AppError::unauthorized("INVALID_TOKEN", "令牌类型不正确"));
}
```

- 访问令牌有效期 15 分钟，泄露窗口短；撤销依赖 Refresh Token 一次性旋转（Redis 存 `jti`/token 映射，消费即删除）与短过期；
- `jti`/刷新令牌是否有绑定用户、有效期都在第 14 章实现；注销时撤销刷新令牌；
- 生产部署要求：
  - `jwt_secret` 至少 32 字节随机值（`openssl rand -hex 32`），通过环境变量或 `config/prod.toml` 注入，禁止提交到仓库；
  - 生产禁用默认开发密钥：本章在 `config.rs::validate` 中加入检查。

```rust
if self.is_production() {
    if self.auth.jwt_secret == "dev-only-secret-change-me-in-production-0123456789" {
        return Err(ConfigError::Message(
            "生产环境禁止使用默认开发 JWT 密钥，请通过环境变量或 prod.toml 配置独立密钥".into(),
        ));
    }
    if self.cors.allowed_origins.iter().any(|origin| origin.trim() == "*") {
        return Err(ConfigError::Message("生产环境禁止 cors.allowed_origins 使用通配符 *".into()));
    }
}
```

配置错误让进程**启动即失败**（fail fast），而不是带着默认密钥上线。

## 26.3 授权：对象级与功能级

### 26.3.1 对象级授权（防 BOLA/IDOR）

典型越权场景：用户 A 拿到用户 B 的借阅 ID / 预约 ID，直接调用归还或取消接口。BookHub 在业务层逐资源校验归属：

| 接口 | 校验逻辑 |
|---|---|
| `POST /loans/{id}/return` | 锁行后校验 `loan.user_id == auth.id \|\| auth.role == "admin"`，否则 403 |
| `PUT/DELETE /reviews/{id}` | 仅评价作者本人可改删 |
| `POST /reservations/{id}/cancel` | `reservation.user_id == auth.id \|\| admin` |
| `GET /users/me/loans` | 强制条件 `user_id = auth.id`，不接受客户端传 user_id |
| `GET /loans`（管理员列表） | `AdminUser` 提取器，普通用户 403 |

测试 `tests/loans.rs` 覆盖了「其他用户不能归还别人的借阅」等用例。新增资源接口时请把这条写进代码评审清单：**每个按 ID 操作的接口，都要回答「这个 ID 属于当前用户吗？」**。

### 26.3.2 功能级授权（防 BFLA）

- 管理员接口统一使用 `AdminUser` 提取器（`src/auth/extract.rs`），角色来自校验过的 JWT claims；
- 注册接口强制 `role = "member"`，不读取请求体中的角色字段；
- 修改角色只能通过数据库迁移或运维脚本，没有暴露给 API；
- 角色在 JWT 中固化 15 分钟：管理员被降权后最多 15 分钟令牌仍有效（短 TTL 的取舍）；如要求即时生效，可在关键管理操作中回查数据库用户状态。

### 26.3.3 SQL 注入防护

BookHub 所有 SQL 使用 sqlx 绑定参数：

- 固定 SQL：`sqlx::query("... WHERE id = $1").bind(id)`；
- 动态筛选：`QueryBuilder` 只拼接**静态代码常量**片段，用户输入一律 `push_bind`（例如图书搜索的 `ILIKE $n`、审计筛选条件）；
- 仅个别固定拼接视图 SQL 使用 `AssertSqlSafe` 显式声明安全（无用户输入）。

禁止在 SQL 中 `format!` 用户输入；需要动态表名/排序方向时使用枚举白名单映射为静态字符串（BookHub 的 `BookSort` 正是如此）。

## 26.4 资源消耗与输入边界

### 26.4.1 全链路资源限制

| 位置 | 限制 | 代码位置 |
|---|---|---|
| 网关/中间件层 | 认证接口按 IP 10 次/分钟，业务接口按用户（未登录按 IP）120 次/分钟 | `src/rate_limit.rs` |
| 请求体 | 最大 2MB（`DefaultBodyLimit`） | `src/routes.rs` |
| 请求超时 | 全局 10s（`TimeoutLayer` 返回 408） | `src/routes.rs` |
| 分页 | `page_size` 规范化到 1..=50 | `src/pagination.rs` |
| 封面上传 | 最大 2MB；仅 JPEG/PNG/WebP 魔数；随机 UUID 文件名；忽略客户端 Content-Type 与扩展名 | `src/modules/books/service.rs` |
| 数据库连接 | `database.max_connections`（默认 10） | `src/config.rs` |
| 幂等请求体缓存 | 超过 2MB 直接放行不缓存（避免内存放大） | `src/idempotency.rs` |

### 26.4.2 上传安全

`save_cover` 已经实现多层防护，值得逐条理解：

1. **不信任客户端文件名**：不保存原始文件名，使用 `Uuid::now_v7()` + 检测出的扩展名（`jpg/png/webp`），彻底消除路径穿越（`../../etc/passwd`）与同名覆盖；
2. **不信任 Content-Type 与扩展名**：通过文件头魔数 `detect_image_ext` 判断真实类型，拒绝伪装成图片的 HTML/JS/可执行文件；
3. **大小限制**：`MAX_COVER_BYTES` 2MB，同时在 `save_cover` 与请求体上限两层限制；
4. **静态文件响应头**：安全中间件统一加 `X-Content-Type-Options: nosniff`，即使浏览器对上传目录有猜测，也不会把文件当 HTML/JS 执行；
5. **生产建议**：上传目录放在独立域名/对象存储（隔离主站 Cookie 与 Origin），并对 `/uploads` 响应加 `Content-Disposition: attachment` 或交由 CDN 做图片处理；本教学项目使用本地 `ServeDir`。

### 26.4.3 限流与代理头信任边界

`rate_limit::client_ip` 依次读取 `X-Forwarded-For` 第一个地址、`X-Real-IP`，再到 `127.0.0.1`。这适用于**前面有可信反向代理（Nginx/Traefik/云 LB）且代理会覆盖/清洗这两个头**的部署；如果 BookHub 直接暴露公网，客户端可以伪造 `X-Forwarded-For` 绕过按 IP 限流。生产部署必须满足：

- 只允许可信代理访问应用端口（安全组 / 网络策略），由代理重写 `X-Forwarded-For`（而不是追加用户提供的值）；
- 或者扩展 `RateLimitSection` 增加 `trust_proxy: bool`，直连时忽略转发头，仅使用 `ConnectInfo<SocketAddr>` 真实地址；
- 多实例限流共享 Redis 键，天然分布式一致；但 Redis 故障时 fail-open，需配合网关层限流兜底。

## 26.5 浏览器与传输安全

### 26.5.1 CORS 收紧

第 10 章的 CORS 是 `Any / Any / Any`，开发时方便，但生产环境意味着任意网站都能带着用户凭据读取接口响应（即使本站使用 Authorization 头而非 Cookie，过度放开仍会增加被恶意前端滥用的风险）。本章新增 `[cors] allowed_origins` 配置：

```toml
[cors]
# 允许跨域的前端源（精确匹配 scheme://host[:port]）；"*" 仅建议本地开发使用，生产环境会被 validate 拒绝
allowed_origins = ["http://localhost:3000", "http://localhost:5173"]
```

`routes.rs` 中按配置构造 `CorsLayer`：

```rust
fn cors_layer(allowed_origins: &[String]) -> CorsLayer {
    let allow_origin = if allowed_origins.iter().any(|origin| origin.trim() == "*") {
        AllowOrigin::any()
    } else {
        let origins = allowed_origins
            .iter()
            .filter_map(|origin| HeaderValue::from_str(origin.trim()).ok())
            .collect::<Vec<_>>();
        AllowOrigin::list(origins)
    };

    CorsLayer::new()
        .allow_origin(allow_origin)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            HeaderName::from_static("idempotency-key"),
            HeaderName::from_static("x-request-id"),
        ])
        .expose_headers([
            HeaderName::from_static("x-request-id"),
            HeaderName::from_static("x-ratelimit-limit"),
            HeaderName::from_static("x-ratelimit-remaining"),
            header::RETRY_AFTER,
            HeaderName::from_static("idempotent-replayed"),
        ])
        .max_age(Duration::from_secs(600))
}
```

设计说明：

- **精确白名单**：只对配置的前端源返回 `Access-Control-Allow-Origin`，未知源不返回该头；不使用 `*` 与凭据组合；
- **明确方法**：只允许业务需要的方法，不允许 `TRACE`/`CONNECT`；
- **明确请求头**：`Authorization`、`Content-Type`、`Idempotency-Key`、`X-Request-Id`；
- **暴露必要的响应头**：前端需要读取请求 ID、限流剩余次数、`Retry-After`、幂等重放标记；
- 未开启 `allow_credentials`：BookHub 认证使用 Bearer Token（存前端内存或安全存储），不依赖跨站 Cookie，天然降低 CSRF 面；未来若使用 Cookie，需配套 `SameSite`、`Secure`、CSRF Token 与精确 CORS。

### 26.5.2 安全响应头中间件

`src/security.rs` 的中间件挂在最外层，所有响应（包括 404、CORS 预检、限流 429）都会带上：

```rust
pub async fn headers_middleware(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response<Body> {
    let is_docs = {
        let path = request.uri().path();
        path.starts_with("/swagger-ui") || path.starts_with("/api-docs")
    };

    let mut response = next.run(request).await;
    let headers = response.headers_mut();

    headers.insert(HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff"));
    headers.insert(HeaderName::from_static("x-frame-options"), HeaderValue::from_static("DENY"));
    headers.insert(HeaderName::from_static("referrer-policy"), HeaderValue::from_static("no-referrer"));
    headers.insert(HeaderName::from_static("permissions-policy"), HeaderValue::from_static(PERMISSIONS_POLICY));
    headers.insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(if is_docs { CSP_DOCS } else { CSP_API }),
    );
    if state.config.is_production() {
        headers.insert(HeaderName::from_static("strict-transport-security"), HeaderValue::from_static(HSTS));
    }

    response
}
```

各头的作用：

| 响应头 | 值 | 防御目标 |
|---|---|---|
| `X-Content-Type-Options` | `nosniff` | 阻止 MIME 嗅探（尤其保护 `/uploads`） |
| `X-Frame-Options` + CSP `frame-ancestors` | `DENY` / `'none'` | 点击劫持（禁止页面被 iframe 嵌套） |
| `Content-Security-Policy` | API 响应：`default-src 'none'; frame-ancestors 'none'; base-uri 'none'` | 最小化 API 响应被当作页面渲染时的资源加载能力 |
| `Referrer-Policy` | `no-referrer` | 防止 URL 中的信息通过 Referer 泄露到第三方 |
| `Permissions-Policy` | `camera=(), microphone=(), geolocation=()` | 禁用不需要的浏览器硬件权限 |
| `Strict-Transport-Security`（仅生产） | `max-age=31536000; includeSubDomains` | 强制浏览器后续走 HTTPS，防降级/SSL 剥离 |

**CSP 与 Swagger UI**：Swagger UI 需要内联脚本与样式，若统一使用严格 CSP 会导致文档页白屏。中间件对 `/swagger-ui` 与 `/api-docs` 使用放宽策略 `default-src 'self' 'unsafe-inline' data:; frame-ancestors 'none'`，既保证文档可用，又保留禁止嵌套的保护。生产环境更安全的做法是直接关闭 Swagger UI（或只在内网开启）。

### 26.5.3 生产环境还应做的事

- **Swagger UI / OpenAPI JSON**：生产环境建议只在内网开放，或通过配置开关关闭文档路由；
- **`/metrics`**：放在内网或加独立认证，不让公网抓取；
- **HTTPS 终止**：TLS 在负载均衡/反向代理终止，应用只监听内网；HSTS 在 HTTPS 环境下发送；
- **错误页面**：BookHub 的 `AppError` 已隐藏内部细节；但 axum 默认提取器拒绝与 404/405 仍可能返回纯文本，生产网关可统一美化错误页，或按第 24 章练习实现统一信封；
- **Grafana/Prometheus/Jaeger 默认密码与端口**：Compose 仅用于本地；生产必须改密、加认证、限制访问来源。

## 26.6 依赖与供应链安全

### 26.6.1 威胁模型

现代 Rust 项目依赖树可能有 300+ crate，风险包括：

- 依赖库的已知漏洞（RUSTSEC 公告）；
- 恶意包 / 依赖混淆 / typosquatting；
- 不兼容的许可证；
- Git 来源或未知 registry 的不可审计代码；
- 维护者被钓鱼导致上游投毒（如 `xz` 事件）。

### 26.6.2 工具与实践

1. **提交 `Cargo.lock`**：应用项目必须提交锁文件，保证构建可复现；CI 使用 `--locked`；
2. **`cargo-audit`**：检查依赖树中的 RUSTSEC 漏洞公告：

```bash
cargo install cargo-audit --locked
cd code
cargo audit
```

3. **`cargo-deny`**：一站式检查漏洞、许可证、禁用 crate、来源；本章新增 `code/deny.toml`：

```toml
[advisories]
ignore = []

[licenses]
allow = [
    "MIT", "Apache-2.0", "Apache-2.0 WITH LLVM-exception",
    "BSD-2-Clause", "BSD-3-Clause", "ISC", "Unicode-3.0",
    "Zlib", "MPL-2.0", "BSL-1.0", "CDLA-Permissive-2.0",
    "Unlicense", "CC0-1.0", "0BSD", "MIT-0",
]

[bans]
multiple-versions = "warn"

[sources]
unknown-registry = "deny"
unknown-git = "deny"
```

```bash
cargo install cargo-deny --locked
cd code
cargo deny check
```

> 实际运行 `cargo deny check` 后，如遇未列入白名单的许可证或需要记录例外，按输出逐项评审并补充 `allow` / `ignore`（每条 `ignore` 建议写清原因与复审日期）。

4. **最小特性原则**：工作区依赖统一在根 `Cargo.toml` 管理，关闭不需要的默认特性。例如 OpenTelemetry 只开 `trace` + `http-proto`，sqlx 只开实际需要的驱动/类型特性，避免引入无用代码扩大攻击面与编译时间；
5. **定期升级与公告跟踪**：`cargo update` 后跑全量测试；关注 RustSec Advisory DB、依赖的 GitHub Security Advisory；
6. **`cargo tree` 审计**：`cargo tree -d` 查看重复版本，`cargo tree -i <crate>` 查看某依赖被谁引入；
7. **CI 集成**：第 28 章会把 `cargo audit` / `cargo deny check` 加入 CI 流水线，并配置定期（如每日）依赖扫描与自动告警。

### 26.6.3 容器与运行环境

- 第 27 章 Dockerfile 使用最小运行镜像（distroless / debian-slim 或 alpine 静态链接）、非 root 用户运行；
- 不在镜像中保存 `.env`、`config/prod.toml` 密钥，通过运行时环境变量或 Secret 注入；
- 定期重建基础镜像，修复系统库漏洞；对镜像做漏洞扫描（Trivy / Grype）。

## 26.7 日志、隐私与错误处理

- **不记录敏感数据**：密码、刷新令牌、Authorization 头、请求体绝不进日志 / 审计 / 错误响应；日志只记录元数据（第 22 章）；
- **审计日志**：只记录操作人、动作、资源与摘要，不存请求体（第 19 章）；
- **统一错误信封**：`AppError::Database` / `Internal` 对外只返回 `INTERNAL_ERROR` + 通用文案，详细错误链只进服务端日志，防止泄露 SQL、文件路径、依赖版本；
- **认证错误统一**：登录失败不区分用户不存在与密码错误；JWT 失败统一 `INVALID_TOKEN`；
- **限流响应**：返回 `Retry-After` 与统一错误码 `RATE_LIMITED`，不泄露内部键名；
- **缓存与令牌 TTL**：Refresh Token 在 Redis 中存储带 TTL，消费即删，避免长期残留；
- **数据最小化**：用户响应不含密码哈希；审计详情不存 PII；日志采集侧配置保留周期与访问控制。

## 26.8 安全测试与上线前检查清单

### 26.8.1 本章新增测试：`tests/security.rs`

四个测试锁定安全行为：

1. `security_headers_are_added_to_responses`
   - `/health/live` 返回 `X-Content-Type-Options: nosniff`、`X-Frame-Options: DENY`、`Referrer-Policy: no-referrer`、`Permissions-Policy`、严格 CSP；
   - 开发环境不发送 HSTS；
   - 404 未匹配路由同样带安全头（验证中间件在最外层）。
2. `swagger_ui_gets_relaxed_csp_but_still_has_security_headers`
   - `/swagger-ui/` 的 CSP 含 `'unsafe-inline'` 且 `frame-ancestors 'none'`，其它安全头仍存在。
3. `production_env_adds_hsts_header`
   - 配置 `app.env = "prod"` 时响应带 `Strict-Transport-Security: max-age=31536000; includeSubDomains`。
4. `cors_allows_configured_origin_and_rejects_unknown_origin`
   - 白名单源 `http://localhost:5173` 预检成功并返回 `Access-Control-Allow-Origin`、允许 `POST`、不含 `TRACE`；
   - 非白名单源 `https://evil.example.com` 预检没有 `Access-Control-Allow-Origin`；
   - 实际请求白名单源返回 `Access-Control-Expose-Headers` 包含 `x-request-id` 与限流头。

此外配置单元测试 `production_rejects_default_secret_and_wildcard_cors` 验证生产配置校验；第 24 章错误契约测试与第 13 章用户测试继续保护认证错误行为一致。

### 26.8.2 上线前安全检查清单

```text
认证与授权
□ JWT 密钥 ≥ 32 字节随机值，通过 Secret 注入，生产配置禁止默认值
□ 刷新令牌 TTL、旋转、注销流程已验证
□ 每个按 ID 操作接口都已校验资源归属（BOLA）
□ 所有 /admin 接口使用 AdminUser，普通用户 403
□ 注册/更新用户接口无法修改 role/status 等敏感字段

输入与资源
□ 请求体、上传文件、分页大小、字符串长度均有上限
□ SQL 全部参数绑定，动态字段使用白名单
□ 限流在网关与应用双层生效，可信代理清洗 X-Forwarded-For
□ 超时（应用 10s、数据库 statement_timeout）已配置

浏览器与传输
□ CORS allowed_origins 为精确白名单，生产不含 "*"
□ 安全响应头齐全，生产启用 HTTPS + HSTS
□ Swagger UI、/metrics、Grafana/Prometheus/Jaeger 不对公网开放或已加认证
□ 无 Cookie 认证，或已配置 SameSite/Secure/CSRF 防护

依赖与运维
□ Cargo.lock 已提交，CI 使用 --locked
□ cargo audit / cargo deny check 通过（或例外有记录）
□ 镜像最小化、非 root 运行、不含密钥文件，镜像漏洞扫描通过
□ 日志/审计不包含密码、令牌、请求体等敏感信息
□ 数据库、Redis、Grafana 默认密码已修改，端口最小暴露
```

## C++ 开发者对照

| 主题 | C++ 常见做法 | Rust / BookHub 做法 |
|---|---|---|
| 内存安全 | 依赖编码规范、ASan/Valgrind、智能指针；仍有 UAF/缓冲区溢出风险 | 所有权与借用检查在编译期消除 UAF/缓冲区溢出/数据竞争；不安全块需显式 `unsafe` 审计 |
| 密码哈希 | libsodium `crypto_pwhash` / OpenSSL | `argon2` crate（纯 Rust，默认 Argon2id），同样放线程池避免阻塞 |
| JWT | jwt-cpp / libjwt | `jsonwebtoken`（`rust_crypto` 后端），显式限定算法与 `typ` |
| SQL 注入 | 预处理语句 / ORM 参数绑定 | sqlx 编译期? 运行时绑定 + 类型检查；`QueryBuilder` 静态片段 + 绑定参数 |
| 安全头 | 手写中间件 / nginx 配置 | `security.rs` 中间件，`axum` 响应头操作 |
| CORS | 手写响应头 | `tower-http` `CorsLayer` 配置化白名单 |
| 依赖审计 | Conan/vcpkg 清单、Snyk、手写 SBOM | `Cargo.lock` + `cargo-audit` + `cargo-deny`（漏洞/许可证/来源） |
| 计时攻击 | 手写常量时间比较或库函数 | 密码校验走 Argon2 占位哈希；令牌/签名比较由库实现 |
| 安全测试 | 手工测试 + OWASP ZAP | 契约式集成测试（headers/CORS/401/403/404）+ 自动化扫描工具 |

心智转换：Rust 解决了 C++ 最头疼的一类漏洞（内存安全与数据竞争），但**业务逻辑漏洞与配置错误与语言无关**：BOLA、弱密码策略、错误 CORS、泄露密钥、滥用资源在 Rust 服务中同样存在。好消息是 Rust 的类型系统与 `AppError`、`AdminUser` 提取器、`serde` DTO 分离等机制，让「把安全检查做成默认路径」更容易。

## 常见坑

1. **CORS `Any` + `allow_credentials(true)`**：浏览器标准禁止 `*` 与凭据同用，但某些库会回显请求 Origin，等价于任意站点可带 Cookie 调用；应使用精确白名单（即使当前只用 Bearer Token）。
2. **只校验登录，不校验资源归属**：只要能猜到 UUID/ID 就能读写他人资源。所有对象级接口必须校验 `user_id`/归属关系，并写越权测试。
3. **信任上传文件的扩展名或 Content-Type**：攻击者可上传 `.html`/脚本/SVG（SVG 可含脚本）；必须魔数校验 + 随机文件名 + `nosniff`，生产考虑独立域名托管。
4. **用户枚举侧信道**：错误文案统一了但响应时间不同（缺少占位哈希验证）、注册接口直接报「邮箱已注册」、重置密码不同响应等都会泄露账号存在性；注册冲突提示是常见业务取舍，登录与重置必须谨慎。
5. **生产环境沿用默认密钥/默认密码**：Compose 与 `default.toml` 的默认值只适合本地；配置校验要在启动时拦截已知危险默认值，Secret 通过环境变量/Secret Manager 注入。
6. **错误响应泄露内部信息**：返回 `sqlx::Error` 原文、文件绝对路径、堆栈会帮助攻击者；统一信封 + 日志内部记录。
7. **日志打印敏感数据**：请求体日志、调试日志打印 Authorization 头、审计记录存密码；日志采集与访问控制同样重要。
8. **Swagger UI / 指标 / 管理端口暴露公网**：文档泄露全部接口与参数结构，`/metrics` 泄露路由与业务量，Grafana 默认 `admin/admin` 可直接接管监控；生产需网络隔离或认证。
9. **无条件信任 `X-Forwarded-For`**：直连公网时客户端可任意伪造该头绕过按 IP 限流与审计；必须只在可信代理后使用并确保代理重写该头。
10. **JWT 校验不限定算法**：某些库默认接受令牌头中的 `alg`，可能引发 `alg=none` 或 RS256/HS256 混淆攻击；固定 `algorithms: vec![HS256]` 并校验 `typ`。
11. **依赖不锁版本 / 不审计**：不提交 `Cargo.lock`、随意引入 git 依赖、不关默认特性；应用项目应 `--locked` 构建并定期跑 `cargo audit` / `cargo deny`，每条忽略都要有理由与到期复审。
12. **信任第三方响应**：未来调用外部 API 时不做超时、大小限制与字段校验，可能引入 SSRF、内存耗尽或注入；把外部响应当作不可信输入处理。
13. **忘记校验 `AdminUser` 的新管理接口**：复制路由时漏掉提取器；靠代码评审清单 + 权限测试（未登录 401、普通用户 403、管理员 200）兜底。

## 小结与练习

本章按 OWASP API Security Top 10 对 BookHub 做了系统安全加固：

- **认证**：登录失败路径加入占位 Argon2 校验防计时枚举；生产配置拒绝默认开发 JWT 密钥；JWT 算法白名单与 token 类型校验；
- **授权**：梳理对象级（BOLA）与功能级（BFLA）控制点，全部按归属校验与 `AdminUser` 提取器；
- **资源保护**：限流、请求体限制、超时、分页上限、上传魔数校验与随机文件名；
- **浏览器安全**：配置化 CORS 白名单（精确源 + 明确方法/头/暴露头），最外层安全响应头中间件（nosniff、X-Frame-Options、CSP、Referrer-Policy、Permissions-Policy、生产 HSTS）；
- **供应链**：`code/deny.toml` + `cargo-audit` / `cargo-deny` 实践与 `Cargo.lock` 锁定；
- **验证**：新增 4 个安全测试 + 配置单元测试，给出上线前检查清单。

练习：

1. 给 `RateLimitSection` 增加 `trust_proxy: bool`：为 `false` 时忽略 `X-Forwarded-For` / `X-Real-IP`，改用 `ConnectInfo<SocketAddr>` 获取直连地址，并编写测试验证伪造转发头无法绕过限流。
2. 为生产环境增加 `app.swagger_enabled: bool` 配置（默认开发开启、生产关闭），关闭时 `/swagger-ui` 与 `/api-docs/openapi.json` 返回 404，并更新 OpenAPI 测试。
3. 实现统一的 404/405/提取器拒绝（非法 JSON、非法 UUID、413 超限）错误信封，使所有响应都符合 `{error:{code,message,details}}` 契约，并补全 `tests/errors.rs`。
4. 运行 `cargo install cargo-audit cargo-deny --locked && cargo audit && cargo deny check`，根据输出处理其中的许可证/多版本/漏洞告警（记录每条例外的理由）。
5. 设计「重置密码」流程的安全方案：一次性令牌存储（Redis TTL + 单次消费）、不泄露邮箱是否存在、限流、审计日志；先用文字/接口设计描述，再尝试实现其中纯函数与存储层测试。
6. 使用 `docker run --rm -v "$PWD:/src" aquasec/trivy fs /src` 或类似工具对项目做一次依赖/配置扫描，整理出需要修复的项。

下一章进入**容器化与部署**：为 BookHub 编写多阶段 Dockerfile（缓存依赖、非 root 运行、最小镜像），把应用与 PostgreSQL、Redis、Prometheus、Grafana、Jaeger 编排为完整 Compose，讨论数据库迁移策略与 Kubernetes 部署要点。
