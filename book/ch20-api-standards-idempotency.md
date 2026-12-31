# 第 20 章 API 工程化：约定、错误码与幂等键

> **本章目标**
>
> - 固化 BookHub 的 API 约定：URL 风格、方法/状态码语义、统一响应与错误信封、分页、时间与金额格式
> - 整理一份稳定的**错误码清单**，把它当作对客户端公开的契约来维护
> - 理解为什么“网络重试/用户连点”会让借书接口重复执行，以及 `Idempotency-Key` 如何保证安全重试
> - 用 Redis 实现通用幂等中间件：`Processing/Completed` 状态机、请求体指纹、响应重放、并发冲突与失败释放
> - 掌握幂等中间件与限流、审计的装配顺序，以及 Redis 故障时的降级行为

本章对应代码：`code/bookhub/src/idempotency.rs`、`src/routes.rs`、`tests/idempotency.rs`（tag `ch20`）。

---

## 20.1 把约定写下来：BookHub API 规范

经过了 20 章的演进，BookHub 的接口风格其实已经稳定，只是散落在各章里。这一节把它们明确成规范——**规范的价值在于让新接口“照着做就对了”，客户端也能按统一规则处理所有错误**。

### 20.1.1 URL 与方法

| 约定 | 示例 | 说明 |
|---|---|---|
| 统一前缀 `/api/v1` | `/api/v1/books` | 版本号放在路径里；破坏性变更开 `/api/v2`，旧版本并行一段后再下线 |
| 资源用**复数名词** | `/books`、`/authors`、`/loans`、`/reservations` | 不出现动词式路径如 `/getBooks` |
| 资源 id 放路径段 | `GET /books/{id}`、`PUT /books/{id}` | id 一律 UUID（v7 主键，见第 12 章） |
| 嵌套不超过两层 | `GET /books/{book_id}/reviews`、`POST /books/{book_id}/copies` | 更深的关联通过过滤参数表达（如 `/loans?user_id=`） |
| 状态变更动作用子资源 POST | `POST /loans/{id}/return`、`POST /loans/{id}/renew`、`POST /reservations/{id}/cancel` | 不发明奇怪的 HTTP 方法，也不在 POST body 里塞 `action` 字段 |
| 当前用户资源用 `/users/me/...` | `GET /users/me`、`GET /users/me/loans`、`GET /users/me/reservations` | 避免让客户端传自己的 user_id |
| 管理端接口用 `/admin/...` 或 `AdminUser` 提取器 | `GET /admin/audit-logs`、`POST /authors` | 权限写进 handler 签名：`AdminUser` 负责 401/403 |
| 查询参数：过滤、排序、分页、搜索 | `?keyword=rust&sort=rating_desc&page=1&page_size=10` | 排序等值走白名单枚举（第 15 章），绝不直接拼用户输入 |

### 20.1.2 状态码语义

| 状态码 | 含义 | BookHub 示例 |
|---|---|---|
| 200 OK | 查询或更新成功 | 借阅列表、续借、归还、取消预约 |
| 201 Created | 创建成功 | 注册、创建图书、借书、发表评价、预约、入库副本 |
| 204 No Content | 删除成功，无响应体 | 删除图书/作者/评价、登出 |
| 400 Bad Request | 参数格式/业务前置校验失败 | `VALIDATION_ERROR`、`INVALID_STATUS`、`INVALID_YEAR`、`UNSUPPORTED_IMAGE` |
| 401 Unauthorized | 未认证或令牌无效 | `MISSING_TOKEN`、`INVALID_TOKEN`、`INVALID_CREDENTIALS` |
| 403 Forbidden | 已认证但无权限 | 普通用户访问管理接口、修改他人评价、`USER_DISABLED` |
| 404 Not Found | 资源不存在 | 图书/借阅/评价不存在 |
| 409 Conflict | 与当前状态冲突（业务拒绝） | `ISBN_TAKEN`、`NO_AVAILABLE_COPY`、`LOAN_LIMIT_EXCEEDED`、`BOOK_RESERVED`、`IDEMPOTENCY_KEY_REUSED` |
| 429 Too Many Requests | 被限流，带 `Retry-After` | `RATE_LIMITED`（第 19 章） |
| 500 Internal Server Error | 未预期错误，不泄露细节 | `INTERNAL_ERROR`（详细错误只进日志） |

经验法则：**400 是“请求本身有问题”，409 是“请求没错但和当前状态冲突”**。比如重复借同一本书是 409 `ALREADY_BORROWED`，而不是 400；逾期状态下续借也是 409 `LOAN_OVERDUE`。

### 20.1.3 响应体格式

- **单个资源**：直接返回资源 JSON（如 `BookResponse`），不额外包 `{ "data": ... }`；
- **列表**：统一分页信封：

```json
{ "items": [ ... ], "total": 42, "page": 1, "page_size": 10 }
```

`page_size` 由 `PageQuery::normalized()` 限制在 1~50，`page` 至少为 1；注意分页字段在 Query 结构体里必须**平铺**（`serde_urlencoded` 不支持 `#[serde(flatten)]`，第 15 章的坑）。

- **错误**：所有错误响应统一信封（`src/error.rs` 的 `AppError::into_response`）：

```json
{
  "error": {
    "code": "LOAN_LIMIT_EXCEEDED",
    "message": "最多同时借阅 5 本图书",
    "details": null
  }
}
```

`details` 仅在字段校验失败时是 `{ "字段": ["错误消息"] }` 对象；`message` 面向使用者，`code` 面向程序判断。

### 20.1.4 数据类型约定

| 类型 | 约定 | 示例 |
|---|---|---|
| 时间 | RFC 3339 / ISO 8601，UTC 时区 | `2026-12-31T11:08:09.026502Z` |
| 金额 | 整数“分”，字段名以 `_cents` 结尾，绝不用浮点 | `overdue_fine_cents: 300` |
| id | UUID 字符串（v7，随时间递增） | `0190f3c0-...` |
| 布尔/可空 | 明确的 `null`，不用空串或 0 代替 | `returned_at: null`、`queue_position: null` |
| 枚举字符串 | snake_case 小写 | `status: "ready"`、`sort=rating_desc` |

`Idempotency-Key` 等自定义请求头统一用 kebab-case（HTTP 头大小写不敏感，axum 侧按小写读取）。

### 20.1.5 错误码清单

错误码是对客户端公开的契约，一旦发布不要改变含义；新增场景就新增码。以下是截至本章 BookHub 的全部错误码：

| 领域 | 错误码 | HTTP | 触发场景 |
|---|---|---|---|
| 通用 | `VALIDATION_ERROR` | 400 | 请求字段校验失败（`details` 给出逐字段消息） |
| 通用 | `NOT_FOUND` | 404 | 资源不存在 |
| 通用 | `INTERNAL_ERROR` | 500 | 未预期错误（不泄露 SQL/路径） |
| 通用 | `INVALID_STATUS` | 400 | 查询参数或状态枚举值非法（`loans` / `reservations` / `copies`） |
| 认证 | `MISSING_TOKEN` / `INVALID_TOKEN` | 401 | 缺少 Bearer 令牌 / 令牌无效或过期 |
| 认证 | `INVALID_CREDENTIALS` | 401 | 用户名/邮箱或密码错误（不区分“用户不存在”） |
| 认证 | `INVALID_REFRESH_TOKEN` | 401 | refresh token 无效、已用过或已登出 |
| 认证 | `USER_DISABLED` | 403 | 账号被禁用 |
| 认证 | `INVALID_USERNAME` | 400 | 用户名含非法字符 |
| 认证 | `FORBIDDEN` | 403 | 已登录但无权限（非管理员、操作他人资源） |
| 用户 | `USERNAME_TAKEN` / `EMAIL_TAKEN` | 409 | 注册重复 |
| 目录 | `AUTHOR_IN_USE` | 409 | 作者名下仍有图书，不能删除 |
| 目录 | `CATEGORY_TAKEN` | 409 | 分类名重复 |
| 目录 | `ISBN_TAKEN` | 409 | ISBN 重复 |
| 目录 | `INVALID_YEAR` / `INVALID_REFERENCE` | 400 | 出版年份越界 / 作者或分类不存在 |
| 封面 | `EMPTY_FILE` / `FILE_TOO_LARGE` / `UNSUPPORTED_IMAGE` / `MISSING_FILE` / `INVALID_MULTIPART` | 400 | 封面上传校验 |
| 副本 | `BARCODE_TAKEN` | 409 | 条码重复 |
| 副本 | `COPY_HAS_OPEN_LOAN` | 409 | 借出中的副本不能手工改状态 |
| 借阅 | `NO_AVAILABLE_COPY` | 409 | 没有可借副本 |
| 借阅 | `LOAN_LIMIT_EXCEEDED` | 409 | 达到同时借阅上限 |
| 借阅 | `OVERDUE_LOANS_EXIST` | 409 | 有逾期未还图书，暂不能借 |
| 借阅 | `ALREADY_BORROWED` | 409 | 已借阅同一本书未还 / 已借阅时再预约 |
| 借阅 | `LOAN_ALREADY_RETURNED` | 409 | 归还或续借已归还的借阅 |
| 借阅 | `LOAN_OVERDUE` | 409 | 逾期借阅不能续借 |
| 借阅 | `RENEW_LIMIT_REACHED` | 409 | 超过续借次数上限 |
| 借阅 | `COPY_ALREADY_BORROWED` | 409 | 并发兜底：部分唯一索引冲突 |
| 借阅 | `BOOK_RESERVED` | 409 | 可借副本已被预约读者预留 |
| 借阅 | `RESERVATION_EXISTS` | 409 | 有人排队/待取，不能续借 |
| 评价 | `ALREADY_REVIEWED` | 409 | 同一用户重复评价同一本书 |
| 预约 | `ALREADY_RESERVED` | 409 | 已有进行中的预约 |
| 预约 | `COPIES_AVAILABLE` | 409 | 当前有可借副本，无需预约 |
| 预约 | `INVALID_RESERVATION_STATUS` | 409 | 取消已结束的预约 |
| 基础设施 | `RATE_LIMITED` | 429 | 触发限流，带 `Retry-After` |
| 幂等 | `INVALID_IDEMPOTENCY_KEY` | 400 | key 为空、超 64 位或含非法字符 |
| 幂等 | `INVALID_BODY` | 400 | 幂等中间件读取请求体失败或超过 2MB |
| 幂等 | `IDEMPOTENCY_KEY_REUSED` | 409 | 同一个 key 搭配了不同的请求体 |
| 幂等 | `IDEMPOTENCY_IN_PROGRESS` | 409 | 相同 key 的请求正在处理中（带 `Retry-After: 1`） |

---

## 20.2 为什么需要幂等键

先看两个真实场景：

1. **客户端超时重试**：读者点“借书”，服务端其实已经创建了借阅并扣了副本，但响应在网络上丢了；客户端超时后自动重试，或者用户以为没成功又点了一次——第二次请求被当成新的借书请求，如果还有别的副本，就会**借出两本同一本书**（或得到奇怪的 `ALREADY_BORROWED`）。
2. **移动端弱网**：请求发出后切网，重试与原始请求几乎同时到达服务端，两个请求并发通过了“未重复借阅”检查？第 16 章的图书锁挡住了同一本书的重复借阅，但“归还”“预约”“Post 评论”等场景未必有这种天然去重。

HTTP 语义里，GET/PUT/DELETE 天然幂等，而 POST 不幂等。业界通用做法是客户端为每次**业务操作**生成一个唯一键（通常是 UUID），放在 `Idempotency-Key` 请求头里；同一个键的重试，服务端要返回与首次相同的结果，而不是再次执行业务。

| 请求 | 无幂等键 | 带 `Idempotency-Key: k1` |
|---|---|---|
| 第一次 `POST /loans` | 创建借阅 → 201 | 创建借阅 → 201，并记录 `k1 → 响应快照` |
| 重试 `POST /loans`（同一个 `k1`） | 冲突/重复借阅 | 直接重放 201 与相同响应体，带 `Idempotent-Replayed: true` |
| 同一个 `k1` 但请求体不同 | — | 409 `IDEMPOTENCY_KEY_REUSED` |

---

## 20.3 幂等中间件设计

### 20.3.1 作用范围与 Key 设计

幂等中间件挂在 `/api/v1` 最外层，只对**写方法（POST/PUT/PATCH/DELETE）且携带 `Idempotency-Key` 头**的请求生效——没有该头的请求完全按原逻辑处理，所以所有历史客户端与既有测试零改动。

Key 的组成经过精心设计：

```text
bookhub:idempotency:{identity}:{METHOD}:{path}:{key}

identity = user:{jwt.sub}   （已登录）
         | ip:{client_ip}    （未登录，如注册接口）
```

- **包含身份**：不同用户碰巧用了相同的 `Idempotency-Key`（比如客户端都从 1 开始编号）互不干扰，也防止 A 用 B 的 key 拿到 B 的响应快照；
- **包含方法与路径**：同一个 key 用在 `POST /loans` 与 `POST /reservations` 上不是同一次操作；
- **包含业务 key**：由客户端生成，要求 1~64 位字母、数字、`-`、`_`（`is_valid_key` 校验，非法返回 400 `INVALID_IDEMPOTENCY_KEY`），防止把任意字符串拼进 Redis key 造成注入或超长 key。

### 20.3.2 记录结构与状态机

Redis 里存的是一个 JSON 记录：

```rust
#[derive(Debug, Serialize, Deserialize)]
struct IdempotencyRecord {
    fingerprint: String,
    state: IdempotencyState,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum IdempotencyState {
    Processing,
    Completed {
        status: u16,
        content_type: Option<String>,
        body: String,
    },
}
```

状态机：

```text
               SET NX PX 30s                 下游 2xx                 SET EX 24h
  （无记录） ─────────────────► Processing ─────────────► Completed（保存响应快照）
                                    │                           │
                                    │ 下游非 2xx（DEL 释放）      │ 相同 key + 相同指纹
                                    ▼                           ▼
                               （无记录，可重试）          重放快照 + Idempotent-Replayed: true
```

- `fingerprint` 是请求体的指纹：FNV-1a 64 位哈希（`payload_fingerprint`，输出 16 位十六进制）。它不是密码学哈希，只用来判断“同一个 key 的请求内容是否一致”；对空串的结果固定为 `cbf29ce484222325`，单元测试锁定了这一点；
- 占位用 `SET NX PX 30000`（第 18 章的 `cache::set_nx_px`），保证同一 key 的并发请求只有一个能进入下游，持有者崩溃后最多 30 秒自动释放；
- 成功快照 TTL 24 小时（`SET EX 86400`），覆盖绝大多数客户端重试窗口；过期后同一个 key 会被当成新请求——客户端应生成新 key，服务端也有 24 小时窗口兜底；
- 失败（4xx/5xx）会 `DEL` 占位而不是缓存错误：借书因为“暂无可借副本”失败后，用户等书还回来再用同一个 key 重试应当成功；如果缓存了失败结果反而阻止了合理重试。

### 20.3.3 特殊错误场景

| 场景 | 行为 | 错误码 |
|---|---|---|
| 已有 `Completed` 且指纹一致 | 重建响应：状态码、`Content-Type`、响应体原样返回，附加 `Idempotent-Replayed: true` | — |
| 已有记录但指纹不同 | 拒绝，不执行下游 | 409 `IDEMPOTENCY_KEY_REUSED` |
| 已有记录是 `Processing`（并发中） | 返回 409 + `Retry-After: 1`，客户端稍后用同一个 key 重试 | 409 `IDEMPOTENCY_IN_PROGRESS` |
| `SET NX PX` 没抢到占位 | 再读一次记录：如果刚好变成 `Completed` 就重放；否则按并发中处理 | 同上 |
| Redis 读/写失败 | 记 warn，**放行本次请求直接执行下游**（幂等保证降级，不能因 Redis 抖动作废写请求） | — |
| 非法 key | 在读取请求体之前就拒绝 | 400 `INVALID_IDEMPOTENCY_KEY` |

### 20.3.4 请求体缓冲与响应重建

中间件需要读请求体计算指纹，但请求体是只消费一次的流。做法是拆开 `Request`：

```rust
let (parts, body) = request.into_parts();
let bytes = match axum::body::to_bytes(body, MAX_BODY_BYTES).await {
    Ok(bytes) => bytes,
    Err(_) => return AppError::bad_request("INVALID_BODY", "读取请求体失败或请求体过大").into_response(),
};
let fingerprint = payload_fingerprint(&bytes);
let request = Request::from_parts(parts, Body::from(bytes));
```

`MAX_BODY_BYTES = 2MB`，与全局 `DefaultBodyLimit` 保持一致。注意这一步**只对带 `Idempotency-Key` 的写请求执行**，普通请求（包括文件上传等流式 body）不会被整块读入内存。

成功响应同理：先把下游 `Response` 拆成 `(parts, body)`，读出字节保存快照，再用 `Response::from_parts(parts, Body::from(body_bytes))` 原样还给客户端——首次请求的响应头、状态码、字节体完全不变。快照里只保存 UTF-8 文本响应体（BookHub 的 API 全是 JSON）；若未来有二进制下载接口需要幂等，应把 `body: String` 改为字节数组或 base64。

---

## 20.4 中间件装配顺序

`src/routes.rs` 中的最终装配：

```rust
let api_v1 = auth_routes
    .merge(business_routes)
    .route_layer(middleware::from_fn_with_state(state.clone(), audit_middleware))
    // 幂等中间件放在最外层：重放的响应直接短路返回，不会重复触发审计与业务逻辑
    .route_layer(middleware::from_fn_with_state(state.clone(), idempotency_middleware));
```

请求进入顺序变成：

```text
Idempotency → Audit → RateLimit → Handler
```

- **幂等在最外层**：重放的响应在这里直接短路返回，不会再次进入审计、限流（命中缓存的重放很便宜）与业务逻辑——审计表不会出现“同一次借书两条记录”；
- 首次请求在幂等中间件里占位后，继续经过 Audit（成功才落审计）、RateLimit（真正消耗业务令牌）到 handler；
- 如果未来希望重放也受速率限制防护，可以把限流放到幂等之外，代价是重放也会消耗配额。

---

## 20.5 测试：真实借书链路的幂等验证

`tests/idempotency.rs` 四个用例全部走完整路由栈（含限流、审计、幂等、事务）：

1. **`borrow_with_idempotency_key_replays_same_response`**
   - 首次 `POST /loans` 带 `Idempotency-Key: borrow-key-1` → 201，响应无 `Idempotent-Replayed`；
   - 同一请求再发两次 → 都是 201、带 `Idempotent-Replayed: true` 与 `Content-Type: application/json`，响应体与首次**逐字段相等**（包括 `id`、`borrowed_at`）；
   - 数据库 `loans` 表该用户只有 1 条记录，图书 `available_copies=0`（没有多借）；
   - 管理员审计查询 `resource_type=loans` 恰好 1 条——重放不重复审计。
2. **`same_key_with_different_payload_is_rejected`**
   - 同一用户用同一个 key 借另一本书 → 409 `IDEMPOTENCY_KEY_REUSED`，第二本书副本数不变；
   - 换 bob 用相同 key 字符串借书 → 201 且不是重放（身份隔离）；
   - key 含空格、长度 65 → 400 `INVALID_IDEMPOTENCY_KEY`。
3. **`failed_request_releases_key_for_retry`**
   - 图书无副本时借书 → 409 `NO_AVAILABLE_COPY`；管理员补入库副本后，用**同一个 key** 重试 → 201 真实执行（失败不缓存，占位已释放）。
4. **`processing_key_returns_conflict_until_released`**
   - 直接往 Redis 写入一条 `{"fingerprint": ..., "state": {"kind": "processing"}}` 记录模拟并发进行中 → 请求得到 409 `IDEMPOTENCY_IN_PROGRESS`、`Retry-After: 1`，数据库无借阅记录；
   - 删除占位后重试 → 201。

---

## 20.6 C++ 对照

| 概念 | C++ 常见做法 | 本章 Rust / Axum 实现 |
|---|---|---|
| 幂等存储 | 在业务库里建 `idempotency_keys(key, user_id, status, response)` 表，靠唯一索引 + 事务串行化 | Redis `SET NX PX` 占位 + 记录 JSON，读写都在中间件，业务代码零侵入；两种方案都要处理“处理中”状态 |
| 中间件短路 | Servlet Filter / 框架拦截器里提前 `return`，或用装饰器包装 handler | `axum::middleware::from_fn_with_state` 中命中快照直接返回 `Response`，不调用 `next.run` |
| 请求体复用 | 过滤器读完 body 后需要自行缓存再交给下游 | `Request::into_parts()` 取出字节再 `Request::from_parts(parts, Body::from(bytes))` 重建 |
| 指纹哈希 | `std::hash` 或自写 FNV/CRC | 手写 10 行 FNV-1a 64 位，避免为“判断相等”引入额外依赖；明确它不是安全哈希 |
| 状态机 | `enum class IdemState { Processing, Completed }` + JSON 序列化 | `#[serde(tag = "kind", rename_all = "snake_case")]` 枚举，天然映射 JSON 对象并带单元测试 |
| 响应快照 | 手写结构体保存 status/headers/body，容易漏字段 | 保存 `status + content_type + body` 三项并用 `Response::from_parts` 重建；首次响应直接复用原 `parts` |

---

## 20.7 常见坑

1. **只在客户端做防抖**：连点按钮防抖挡不住网络层重试与多端并发，幂等必须由服务端保证。
2. **幂等 key 不按用户隔离**：全局 key 空间会让不同用户撞 key，甚至泄露他人响应快照（必须在 key 里包含 `user:{sub}`）。
3. **不校验请求体指纹**：同一个 key 被误用到不同请求上，直接重放旧响应会造成“明明借了 B 却返回 A 的借阅记录”的幻觉；必须比对指纹并返回 409。
4. **把失败响应也缓存**：用户修正参数或用同一个 key 重试时永远拿到旧错误；只在 2xx 时保存快照，非 2xx 删除占位。
5. **并发请求同时穿透**：先查后写两条命令会让两个并发请求都看到“无记录”；用 `SET NX PX` 原子占位，另一路返回 409 `IDEMPOTENCY_IN_PROGRESS` 让客户端稍后重试。
6. **占位锁不设过期**：处理进程崩溃会让这个 key 永久返回 `IDEMPOTENCY_IN_PROGRESS`；`PX 30000` 保证自动回收。
7. **快照保存失败还假装可靠**：Redis 写快照失败时本次响应仍返回给客户端（业务已成功），但后续重试可能重复执行；至少记录 warn 告警，客户端配合新的 key 或等占位锁过期后重试。这是分布式幂等的固有边界，要在设计文档里写明。
8. **Redis 故障时拒绝所有写请求**：把 `cache::get` / `set_nx_px` 的 `Err` 直接 `?` 变成 500，会让幂等中间件成为新的单点；本章选择 warn 后放行并降级。
9. **中间件顺序放错**：幂等放在审计/限流内层会导致重放被重复审计、重复扣限流配额；本章把它放在最外层，并约定重放不触发审计。
10. **快照存大对象**：上传封面这类响应如果幂等，快照可能达数 MB 且 24 小时占用大量 Redis 内存；对非 JSON、大响应接口建议禁用或缩短 TTL。
11. **忘记校验 key 字符集**：把用户输入原样拼进 Redis key，可能产生超长 key 或带 `:` 的冲突 key；用 `is_valid_key` 白名单校验并限制 64 位。
12. **客户端重试时换了新 key**：每次重试都必须复用同一个 `Idempotency-Key`（只有业务操作本身变化时才换新 key），这是客户端接入文档必须强调的契约。

---

## 20.8 小结与练习

本章完成了 API 工程化收尾：

- 明确并文档化了 BookHub 的 API 规范：URL 风格、状态码语义、统一错误信封、分页信封、时间/金额格式，以及累积全部 40+ 个错误码作为稳定契约；
- 实现通用 `Idempotency-Key` 中间件：Redis `SET NX PX` 占位（30 秒）+ `Completed` 响应快照（24 小时），请求体 FNV-1a 指纹防 key 混用，失败释放占位，重放带 `Idempotent-Replayed: true`，并发返回 `IDEMPOTENCY_IN_PROGRESS`，Redis 故障降级放行；
- 幂等中间件挂在最外层（`Idempotency → Audit → RateLimit → Handler`），重放不重复审计、不重复执行业务；
- 四个集成测试从 HTTP 到数据库验证了重放一致性、key 复用拒绝、失败重试与占位冲突。

**练习**

1. 给预约接口 `POST /reservations` 补一个幂等测试（复用同一中间件，无需改代码），验证同 key 重试只生成一条预约。
2. 把幂等快照的 24 小时 TTL 做成配置项（`[idempotency] ttl_secs = 86400`、`lock_ttl_ms = 30000`），并加启动校验。
3. 在响应头里回显 `Idempotency-Key` 并对首次响应加 `Idempotency-Cached: false`（重放为 `true`），更新测试断言。
4. 给 `IdempotencyState` 增加 `Failed` 状态把 4xx 错误也缓存 1 分钟（可配置开关），讨论它与“失败后允许修正重试”之间的取舍，并用测试固定行为。
5. 实现一个基于数据库的幂等备选方案（`idempotency_keys` 表 + 唯一索引 + `SELECT ... FOR UPDATE`），对比它与 Redis 方案在一致性、性能与清理成本上的差异。
6. 思考题：如果客户端在服务端处理耗时超过 30 秒（占位锁过期）的情况下重试同一个 key，会发生什么？请描述时序并给出至少两种改进方案（例如延长锁 TTL 并续期、或把快照存放在数据库并用唯一约束串行化）。

下一章用 `utoipa` 为这些稳定的接口生成 OpenAPI 文档与 Swagger UI，让契约可浏览、可调试、可导出给前端与测试同学。
