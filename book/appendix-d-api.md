# 附录 D API 一览

本附录汇总 BookHub 对外 HTTP API 的完整清单、鉴权要求、分页与错误约定。契约的机器可读版本是运行服务后导出的 OpenAPI 3.1 文档：

- Swagger UI：`GET /swagger-ui/`
- OpenAPI JSON：`GET /api-docs/openapi.json`

除特别注明外，所有接口路径均以 `/api/v1` 为前缀，请求与响应体为 `application/json`（封面上传为 `multipart/form-data`）。

## D.1 基础约定

| 项目 | 约定 |
|---|---|
| Base URL（本地） | `http://127.0.0.1:3000` |
| API 版本前缀 | `/api/v1` |
| 健康检查 | `/health/live`、`/health/ready`（不在 `/api/v1` 下） |
| 认证方式 | `Authorization: Bearer <access_token>`（JWT，默认 15 分钟有效） |
| 刷新令牌 | 登录/刷新返回的 `refresh_token`（Redis 一次性存储，默认 14 天；刷新即轮换，登出撤销） |
| 时间格式 | RFC 3339 UTC（如 `2026-12-31T08:00:00Z`） |
| ID 格式 | UUID v7（应用侧生成） |
| 分页 | 查询参数 `page`（默认 1）、`page_size`（默认 10，限制 1~50） |
| 分页响应 | `{ "items": [...], "total": 123, "page": 1, "page_size": 10 }` |
| 字段校验 | `validator` 规则失败返回 400 `VALIDATION_ERROR`，`details` 为 `{ "字段": ["错误信息"] }` |
| 最大请求体 | 2 MB（全局 BodyLimit） |
| 请求超时 | 10 秒（返回 408/504 由 TimeoutLayer 决定，见第 10、26 章） |

权限级别：

| 标记 | 含义 |
|---|---|
| 公开 | 无需令牌；匿名即可访问 |
| 登录 | 需要有效 access token（`AuthUser`），账号需为 `active` |
| 管理员 | 需要 `role = "admin"` 的 access token（`AdminUser`），否则 403 `FORBIDDEN` |

> 注册产生的用户角色为 `member`；管理员账号需要直接在数据库中把 `users.role` 更新为 `admin`（书中演示即如此操作）。

## D.2 接口总览（28 个路径 / 42 个操作）

### 健康检查

| 方法 | 路径 | 权限 | 成功 | 说明 |
|---|---|---|---|---|
| GET | `/health/live` | 公开 | 200 | 存活探针：返回 `status/service/version/env`，不访问外部依赖 |
| GET | `/health/ready` | 公开 | 200 / 503 | 就绪探针：检查 PostgreSQL 与 Redis，失败时 `checks` 标注错误项 |

### 认证与用户（auth）

| 方法 | 路径 | 权限 | 成功 | 说明 |
|---|---|---|---|---|
| POST | `/api/v1/auth/register` | 公开 | 201 | 注册：`username` 3~32（字母/数字/下划线，入库转小写）、`email` 合法且 ≤255、`password` 8~72；返回 `UserResponse` |
| POST | `/api/v1/auth/login` | 公开 | 200 | `identifier`（用户名或邮箱）+ `password`；返回 `access_token`、`refresh_token`、`token_type: "Bearer"`、`expires_in`（秒）、`user` |
| POST | `/api/v1/auth/refresh` | 公开（凭 refresh_token） | 200 | 一次性刷新令牌换取新令牌对；旧令牌立即失效 |
| POST | `/api/v1/auth/logout` | 登录 | 204 | 请求体 `refresh_token`，撤销该刷新令牌（幂等） |
| GET | `/api/v1/users/me` | 登录 | 200 | 当前登录用户信息 |

### 作者与分类（authors / categories）

| 方法 | 路径 | 权限 | 成功 | 说明 |
|---|---|---|---|---|
| GET | `/api/v1/authors` | 公开 | 200 | 作者列表；可选 `keyword` 模糊搜索；返回数组 |
| GET | `/api/v1/authors/{id}` | 公开 | 200 | 作者详情 |
| POST | `/api/v1/authors` | 管理员 | 201 | 创建作者（`name`、`bio`） |
| PUT | `/api/v1/authors/{id}` | 管理员 | 200 | 更新作者（部分字段） |
| DELETE | `/api/v1/authors/{id}` | 管理员 | 204 | 删除作者；名下仍有图书时 409 `AUTHOR_IN_USE` |
| GET | `/api/v1/categories` | 公开 | 200 | 分类列表；返回数组 |
| GET | `/api/v1/categories/{id}` | 公开 | 200 | 分类详情 |
| POST | `/api/v1/categories` | 管理员 | 201 | 创建分类（名称唯一） |
| PUT | `/api/v1/categories/{id}` | 管理员 | 200 | 更新分类 |
| DELETE | `/api/v1/categories/{id}` | 管理员 | 204 | 删除分类（图书的 `category_id` 置空） |

### 图书与封面（books）

| 方法 | 路径 | 权限 | 成功 | 说明 |
|---|---|---|---|---|
| GET | `/api/v1/books` | 公开 | 200 | 分页列表；查询参数见 D.3；响应含作者名、分类名、评分均值、可借副本数 |
| GET | `/api/v1/books/hot` | 公开 | 200 | 热门图书榜（近 30 天借阅次数排序，Redis 缓存）；`limit` 默认 10，限制 1~50；返回数组 |
| GET | `/api/v1/books/{id}` | 公开 | 200 | 图书详情（Cache-Aside + 防穿透/击穿/雪崩） |
| POST | `/api/v1/books` | 管理员 | 201 | 创建图书（`title`、`isbn` 可空、`author_id`、`category_id`、`publisher`、`published_year`、`description`） |
| PUT | `/api/v1/books/{id}` | 管理员 | 200 | 更新图书（部分字段） |
| DELETE | `/api/v1/books/{id}` | 管理员 | 204 | 删除图书；存在关联借阅时被外键拒绝 |
| POST | `/api/v1/books/{id}/cover` | 管理员 | 200 | `multipart/form-data`，字段名 `file`；仅 JPEG/PNG/WebP（按魔数），≤ 2 MB；返回更新后的图书 |

### 副本（copies）

| 方法 | 路径 | 权限 | 成功 | 说明 |
|---|---|---|---|---|
| GET | `/api/v1/books/{book_id}/copies` | 管理员 | 200 | 某图书的全部副本列表 |
| POST | `/api/v1/books/{book_id}/copies` | 管理员 | 201 | 入库副本：`barcode` 3~40 且唯一；初始状态 `available` |
| PATCH | `/api/v1/copies/{id}/status` | 管理员 | 200 | 手工修改状态：仅 `available` / `lost` / `repair`；借出中副本 409 `COPY_HAS_OPEN_LOAN` |

### 借阅（loans）

| 方法 | 路径 | 权限 | 成功 | 说明 |
|---|---|---|---|---|
| POST | `/api/v1/loans` | 登录 | 201 | 借书：请求体 `{ "book_id": "<uuid>" }`；支持 `Idempotency-Key`；详见规则 |
| POST | `/api/v1/loans/{id}/return` | 登录（本人或管理员） | 200 | 还书：归还副本、结算逾期罚金、触发预约队列顺延 |
| POST | `/api/v1/loans/{id}/renew` | 登录（本人或管理员） | 200 | 续借：未逾期、未达上限且无人排队时延长 `loan_days` 天 |
| GET | `/api/v1/users/me/loans` | 登录 | 200 | 我的借阅分页列表；忽略 `user_id` 参数 |
| GET | `/api/v1/loans` | 管理员 | 200 | 全部借阅分页列表；可按 `user_id` 筛选 |

借书业务规则（默认配置）：

- 最多同时持有 5 本未归还（`LOAN_LIMIT_EXCEEDED`）；
- 存在逾期未还时禁止借阅（`OVERDUE_LOANS_EXIST`）；
- 同一本书未归还时不可重复借（`ALREADY_BORROWED`）；
- 可借副本被待取预约预留时，非预约持有人不可借（`BOOK_RESERVED`）；预约持有人借到后其 `waiting/ready` 预约自动 `fulfilled`；
- 无可借副本 409 `NO_AVAILABLE_COPY`；并发抢同一副本冲突 409 `COPY_ALREADY_BORROWED`。

续借规则：已归还不可以（`LOAN_ALREADY_RETURNED`）、已逾期不可以（`LOAN_OVERDUE`）、超过 `max_renews`（默认 1）不可以（`RENEW_LIMIT_REACHED`）、该书存在等待/待取预约不可以（`RESERVATION_EXISTS`）。

### 评价（reviews）

| 方法 | 路径 | 权限 | 成功 | 说明 |
|---|---|---|---|---|
| GET | `/api/v1/books/{book_id}/reviews` | 公开 | 200 | 某图书评价分页列表 |
| POST | `/api/v1/books/{book_id}/reviews` | 登录 | 201 | 创建评价：`rating` 1~5、`content` ≤ 2000（可省略）；每人每书一条，重复 409 `ALREADY_REVIEWED` |
| PUT | `/api/v1/reviews/{id}` | 登录（本人或管理员） | 200 | 修改评价（`rating`/`content` 可选） |
| DELETE | `/api/v1/reviews/{id}` | 登录（本人或管理员） | 204 | 删除评价 |

评价增删改在同一事务内更新 `books.rating_sum` / `rating_count`，并删除图书详情缓存。

### 预约（reservations）

| 方法 | 路径 | 权限 | 成功 | 说明 |
|---|---|---|---|---|
| POST | `/api/v1/reservations` | 登录 | 201 | 预约排队：请求体 `{ "book_id": "<uuid>" }` |
| POST | `/api/v1/reservations/{id}/cancel` | 登录（本人或管理员） | 200 | 取消预约（仅 `waiting`/`ready`）；取消 `ready` 时顺延队首 |
| GET | `/api/v1/users/me/reservations` | 登录 | 200 | 我的预约分页列表；`queue_position` 仅 `waiting` 有值 |
| GET | `/api/v1/reservations` | 管理员 | 200 | 全部预约分页列表 |

预约规则：不能预约尚未归还的书（`ALREADY_BORROWED`）、不能重复预约（`ALREADY_RESERVED`）、当前有可借副本时应直接借阅而非预约（`COPIES_AVAILABLE`）。`ready` 预约的取书期限默认 3 天，过期由后台任务清理并顺延队首。

### 管理后台（audit / stats）

| 方法 | 路径 | 权限 | 成功 | 说明 |
|---|---|---|---|---|
| GET | `/api/v1/admin/audit-logs` | 管理员 | 200 | 审计日志分页列表；可按 `actor_id`、`action`、`resource_type` 筛选；`detail` 含 method/path/status/request_id |
| GET | `/api/v1/admin/stats/overview` | 管理员 | 200 | 运营概览：`generated_at`、`realtime`（用户/图书/副本/在借/逾期/预约/借阅总数）、`daily`（最近 7 天聚合，倒序） |

审计日志自动记录所有成功的写请求（POST/PUT/PATCH/DELETE 且 2xx）：`action` 形如 `"POST loans"`、`resource_type` 为路径首段（`books`、`loans`、`reviews` 等），不记录请求体。

## D.3 列表查询参数

所有分页参数遵循：`page = max(page, 1)`，`page_size = clamp(page_size, 1, 50)`，默认 `page=1, page_size=10`。

| 接口 | 额外查询参数 |
|---|---|
| `GET /books` | `keyword`（书名模糊匹配）、`author_id`、`category_id`、`sort`（`newest`（默认）/ `title_asc` / `rating_desc`） |
| `GET /books/hot` | `limit`（默认 10，限制 1~50） |
| `GET /authors` | `keyword`（作者名模糊匹配）；非分页 |
| `GET /users/me/loans`、`GET /loans` | `status`（`active`/`overdue`/`returned`）、`book_id`；管理员列表另支持 `user_id` |
| `GET /books/{book_id}/reviews` | 仅分页参数 |
| `GET /users/me/reservations`、`GET /reservations` | `status`（`waiting`/`ready`/`fulfilled`/`cancelled`/`expired`）、`book_id`；管理员列表另支持 `user_id` |
| `GET /admin/audit-logs` | `actor_id`、`action`、`resource_type` |

非法 `status` 值返回 400 `INVALID_STATUS`。

## D.4 统一错误信封与错误码

所有业务错误（除框架层 405/413/408 等）均为：

```json
{
  "error": {
    "code": "NO_AVAILABLE_COPY",
    "message": "暂无可借副本",
    "details": null
  }
}
```

`VALIDATION_ERROR` 的 `details` 形如 `{ "password": ["密码长度需在 8~72 之间"] }`。500 错误永远不会把 SQL、路径或内部错误链返回给客户端，只写入日志。

| HTTP | `code` | 触发场景 |
|---|---|---|
| 400 | `VALIDATION_ERROR` | 请求 DTO 字段校验失败（`details` 给出字段级信息） |
| 400 | `INVALID_USERNAME` | 注册用户名包含非字母/数字/下划线 |
| 400 | `INVALID_YEAR` | 图书 `published_year` 超出 1000~2100 |
| 400 | `INVALID_REFERENCE` | 创建/更新图书引用了不存在的作者或分类 |
| 400 | `INVALID_STATUS` | 借阅/预约列表的 `status` 过滤值非法；副本状态不可手工设置 |
| 400 | `EMPTY_FILE` / `FILE_TOO_LARGE` / `UNSUPPORTED_IMAGE` | 封面为空 / 超过 2MB / 非 JPEG、PNG、WebP |
| 400 | `INVALID_MULTIPART` / `MISSING_FILE` | 上传表单解析失败 / 缺少 `file` 字段 |
| 400 | `INVALID_IDEMPOTENCY_KEY` / `INVALID_BODY` | 幂等键格式非法 / 读取请求体失败或过大 |
| 401 | `MISSING_TOKEN` | 缺少 `Authorization: Bearer` 令牌 |
| 401 | `INVALID_TOKEN` | access token 无效、过期或令牌类型不对 |
| 401 | `INVALID_CREDENTIALS` | 登录用户名/邮箱或密码错误（不区分两者） |
| 401 | `INVALID_REFRESH_TOKEN` | 刷新令牌无效、已使用或账号不可用 |
| 401 | `USER_NOT_FOUND` | 借书时数据库已无对应用户 |
| 403 | `FORBIDDEN` | 非管理员访问管理接口；操作他人借阅/评价/预约 |
| 403 | `USER_DISABLED` | 账号已被禁用（登录、借书时检查） |
| 404 | `NOT_FOUND` | 资源不存在（图书、作者、分类、副本、借阅、预约、评价等） |
| 409 | `USERNAME_TAKEN` / `EMAIL_TAKEN` | 注册用户名或邮箱冲突 |
| 409 | `ISBN_TAKEN` / `BARCODE_TAKEN` / `CATEGORY_TAKEN` | 图书 ISBN / 副本条码 / 分类名唯一冲突 |
| 409 | `AUTHOR_IN_USE` | 删除仍有图书的作者 |
| 409 | `COPY_HAS_OPEN_LOAN` | 手工修改借出中副本的状态 |
| 409 | `LOAN_LIMIT_EXCEEDED` / `OVERDUE_LOANS_EXIST` / `ALREADY_BORROWED` | 借阅数量上限 / 存在逾期 / 已借同一本书未还 |
| 409 | `BOOK_RESERVED` / `NO_AVAILABLE_COPY` / `COPY_ALREADY_BORROWED` | 副本被预约预留 / 无可借副本 / 并发抢副本失败 |
| 409 | `LOAN_ALREADY_RETURNED` / `LOAN_OVERDUE` / `RENEW_LIMIT_REACHED` / `RESERVATION_EXISTS` | 还书或续借的状态/规则冲突 |
| 409 | `ALREADY_RESERVED` / `COPIES_AVAILABLE` / `INVALID_RESERVATION_STATUS` | 重复预约 / 有可借副本无需预约 / 预约已结束 |
| 409 | `ALREADY_REVIEWED` | 同一用户对同一本书重复评价 |
| 409 | `IDEMPOTENCY_KEY_REUSED` / `IDEMPOTENCY_IN_PROGRESS` | 同一幂等键对应不同请求体 / 同键请求仍在处理中 |
| 429 | `RATE_LIMITED` | 触发限流，响应带 `Retry-After`、`X-RateLimit-Limit: ...`、`X-RateLimit-Remaining: 0` |
| 500 | `INTERNAL_ERROR` | 未预期的服务端错误（细节只进日志） |

> 数据库唯一约束冲突（SQLSTATE 23505）在业务层统一翻译为上面的 409 业务码；未识别约束才会落到 500。

## D.5 请求与响应头

| Header | 方向 | 说明 |
|---|---|---|
| `Authorization: Bearer <token>` | 请求 | 访问令牌（受保护接口必填） |
| `Content-Type: application/json` | 请求/响应 | JSON 接口；封面为 `multipart/form-data` |
| `Idempotency-Key` | 请求 | 可选，仅对 POST/PUT/PATCH/DELETE 生效；1~64 位字母/数字/`-`/`_`；同身份+方法+路径+键在 24 小时内重放成功响应（30 秒处理占位） |
| `X-Request-Id` | 请求/响应 | 未提供时服务端用 UUID 生成；响应与日志（含审计 `detail.request_id`）透传同一值 |
| `traceparent` | 请求 | W3C 追踪上下文（`00-<trace-id>-<span-id>-<flags>`），用于把网关/调用方链路接入 OTel |
| `X-RateLimit-Limit` / `X-RateLimit-Remaining` | 响应 | 当前限流通道的阈值与剩余额度 |
| `Retry-After` | 响应（429 / 幂等处理中） | 建议重试等待秒数 |
| `Idempotent-Replayed: true` | 响应（重放） | 表示本次响应来自幂等快照而非重新执行 |
| `X-Content-Type-Options: nosniff`、`X-Frame-Options: DENY`、`Referrer-Policy: no-referrer`、`Permissions-Policy`、`Content-Security-Policy` | 响应（所有路径） | 安全响应头；生产环境（`BOOKHUB_ENV=prod`）额外返回 `Strict-Transport-Security` |
| `Access-Control-Allow-Origin` 等 | 响应（预检/跨域） | 仅对配置的 `[cors] allowed_origins` 白名单生效；允许方法 GET/POST/PUT/PATCH/DELETE/OPTIONS，允许头 `Authorization`/`Content-Type`/`Idempotency-Key`/`X-Request-Id` |

限流默认值（`config/default.toml`，滑动窗口按 IP/用户）：

| 通道 | 覆盖路由 | 默认阈值 | 身份维度 |
|---|---|---|---|
| auth | `/api/v1/auth/*` | 10 次 / 60 秒 | 客户端 IP（优先 `X-Forwarded-For` 首段） |
| api | 其余 `/api/v1/*` | 120 次 / 60 秒 | 有效 JWT 的 `sub`，否则 IP |

## D.6 不在 OpenAPI 中的路径

| 路径 | 方法 | 说明 |
|---|---|---|
| `/metrics` | GET | Prometheus 文本格式指标；独立于 `/api/v1`，不受业务限流与鉴权影响 |
| `/uploads/{file}` | GET | 封面上传后的静态文件服务（`ServeDir`），文件名由服务端随机生成 |
| `/swagger-ui/` | GET | Swagger UI 页面（放宽 CSP） |
| `/api-docs/openapi.json` | GET | OpenAPI 3.1 JSON 文档 |

## D.7 快速调用示例（curl）

```bash
BASE=http://127.0.0.1:3000

# 1. 注册并登录
curl -s -X POST $BASE/api/v1/auth/register \
  -H 'Content-Type: application/json' \
  -d '{"username":"alice","email":"alice@example.com","password":"password123"}'

TOKEN=$(curl -s -X POST $BASE/api/v1/auth/login \
  -H 'Content-Type: application/json' \
  -d '{"identifier":"alice","password":"password123"}' | jq -r .access_token)

# 2. 浏览图书
curl -s "$BASE/api/v1/books?keyword=rust&sort=rating_desc&page=1&page_size=5"

# 3. 借书（带幂等键，可安全重试）
curl -s -X POST $BASE/api/v1/loans \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -H 'Idempotency-Key: borrow-book-1-attempt-1' \
  -d '{"book_id":"<book-uuid>"}'

# 4. 创建预约
curl -s -X POST $BASE/api/v1/reservations \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"book_id":"<book-uuid>"}'

# 5. 评价（1~5 分）
curl -s -X POST $BASE/api/v1/books/<book-uuid>/reviews \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"rating":5,"content":"非常实用的 Rust 后端书"}'

# 6. 刷新令牌（旧 refresh_token 立即失效）
curl -s -X POST $BASE/api/v1/auth/refresh \
  -H 'Content-Type: application/json' \
  -d '{"refresh_token":"<refresh-token>"}'

# 7. 管理员：查看审计日志与运营概览
curl -s "$BASE/api/v1/admin/audit-logs?action=POST%20loans" \
  -H "Authorization: Bearer $ADMIN_TOKEN"
curl -s "$BASE/api/v1/admin/stats/overview" \
  -H "Authorization: Bearer $ADMIN_TOKEN"

# 8. 可观测性端点
curl -s $BASE/metrics | head
curl -s $BASE/api-docs/openapi.json | jq '.paths | keys | length'   # 28
```
