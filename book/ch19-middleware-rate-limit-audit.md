# 第 19 章 中间件实战：Redis 限流与操作审计

> **本章目标**
>
> - 理解横切关注点（限流、审计）为什么适合放在中间件里，而不是散落在每个 handler
> - 用 Redis ZSET + Lua 脚本实现原子、精确的**滑动窗口限流**，按业务分组设置不同阈值
> - 区分认证接口（按 IP 严格限流）与业务接口（按登录用户限流）的装配方式
> - 实现**成功的写操作自动审计**：解析操作者、资源类型与 id、request_id 入库，管理员可筛选查询
> - 掌握 `route_layer` 分组、`OriginalUri` 还原嵌套路径、限流/审计的失败降级策略

本章对应代码：`code/bookhub/src/rate_limit.rs`、`src/modules/audit/`、`src/routes.rs`、`src/config.rs`、`tests/{rate_limit,audit}.rs`（tag `ch19`）。

---

## 19.1 横切关注点与中间件装配

第 10 章已经搭建了全局中间件栈（Request ID、Trace、CORS、Compression、Timeout、BodyLimit）。本章的两个新需求属于**业务横切关注点**：

- **限流**：同一 IP 狂刷登录接口、同一用户脚本化刷接口，都需要在进入业务逻辑之前拦截；每个 handler 里手写计数既重复又容易漏。
- **审计**：管理员的增删改、读者的借书还书都需要留下“谁、在什么时候、对什么资源、做了什么、请求 id 是多少”的记录，用于追责与排查。

两者都要访问 `AppState`（Redis、数据库、配置）才能工作，因此需要 `axum::middleware::from_fn_with_state(state.clone(), handler_fn)`。与第 10 章的 `from_fn` 不同，`from_fn_with_state` 把状态显式传入中间件，中间件函数签名为：

```rust
pub async fn middleware_fn(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response
```

**中间件的装配结构**（`src/routes.rs`）：

```rust
// 认证接口：按客户端 IP 更严格限流
let auth_routes = crate::modules::users::routes::auth_router()
    .route_layer(middleware::from_fn_with_state(state.clone(), rate_limit::auth_rate_limit));

// 业务接口：按登录用户（未登录回退 IP）限流
let business_routes = Router::new()
    .merge(crate::modules::users::routes::me_router())
    .merge(crate::modules::authors::routes::router())
    // ... books / copies / loans / reviews / reservations ...
    .merge(crate::modules::audit::routes::router())
    .route_layer(middleware::from_fn_with_state(state.clone(), rate_limit::api_rate_limit));

// 审计中间件位于最外层：只记录最终成功的写请求（被限流的 429 不会入库）
let api_v1 = auth_routes
    .merge(business_routes)
    .route_layer(middleware::from_fn_with_state(state.clone(), audit_middleware));
```

三个关键点：

1. **`route_layer` 只对已匹配的路由生效**（404 fallback 不会经过它），正适合按路由组挂载业务中间件；`layer` 则连 fallback 一起包住。
2. **认证接口和业务接口分成两组**：`users::routes` 因此拆成了 `auth_router()`（`/auth/register`、`/auth/login`、`/auth/refresh`、`/auth/logout`）和 `me_router()`（`/users/me`），前者按 IP 限额更低，后者与所有业务接口共用 API 限流。
3. **审计中间件在合并后的最外层**：当限流直接返回 429 时，`next.run(request)` 返回的就是 429，审计中间件判断“非 2xx 不记录”，所以被限流的请求不会污染审计表。同时全局的 `SetRequestIdLayer` 在这之前就已运行，审计能拿到 `x-request-id`。

---

## 19.2 限流算法选型：为什么用滑动窗口

常见限流算法对比：

| 算法 | 思路 | 问题 / 适用场景 |
|---|---|---|
| 固定窗口计数 | 每分钟一个 `INCR` 计数器，满额拒绝 | 临界突刺：第 59 秒来 100 次、第 60 秒再来 100 次，两秒内通过了 200 次 |
| **滑动窗口日志**（本章） | 记录每次请求的时间戳，窗口内数量不超过阈值 | 精确、无临界突刺；每个 key 存 `limit` 个时间戳，适合中小阈值（登录 10/分、API 120/分） |
| 令牌桶 / 漏桶 | 匀速补充令牌，允许一定突发 | 适合保护下游吞吐；需要维护令牌数量，阈值大时内存更省 |

本章用 **Redis ZSET 实现滑动窗口日志**：score 是请求到达的毫秒时间戳，member 是一次请求的唯一标识（`{now_ms}-{uuid}`）。

- 每次请求先 `ZREMRANGEBYSCORE` 删除 `now - window` 之前的记录；
- `ZCARD` 得到窗口内请求数：`>= limit` 则拒绝，并读取最早一条的时间计算 `Retry-After`；
- 否则 `ZADD` 记录本次请求，`PEXPIRE` 给 key 设置一个窗口长度的过期时间。

因为只记录通过检查的请求，ZSET 最大元素数就是 `limit`，内存上界可控；`PEXPIRE` 保证冷门 key 在窗口结束后自动清理，不会永久占用内存。

---

## 19.3 Lua 脚本：把“读-改-写”变成原子操作

如果分成几条 Redis 命令在 Rust 里执行：

```text
1. ZREMRANGEBYSCORE key -inf now-window
2. ZCARD key → 假设得到 9（limit=10）
3. 另一个并发请求也执行到第 2 步，同样得到 9
4. 两个请求都执行 ZADD → 窗口内变成 11 条，超限！
```

在 Redis 中把这段逻辑写成 Lua 脚本，由 `EVAL`/`EVALSHA` 执行时**整个脚本作为一个原子操作运行**（Redis 单线程执行命令，脚本执行期间不会穿插其它命令），从根上消除竞态。`src/rate_limit.rs` 的脚本：

```lua
local key = KEYS[1]
local now = tonumber(ARGV[1])
local window = tonumber(ARGV[2])
local limit = tonumber(ARGV[3])
local member = ARGV[4]

-- 移除窗口之外的旧请求记录
redis.call('ZREMRANGEBYSCORE', key, '-inf', now - window)

local count = redis.call('ZCARD', key)
if count >= limit then
    local oldest = redis.call('ZRANGE', key, 0, 0, 'WITHSCORES')
    local retry = window
    if oldest[2] then
        retry = tonumber(oldest[2]) + window - now
    end
    if retry < 1 then retry = 1 end
    return {0, math.floor(retry), 0}
end

redis.call('ZADD', key, now, member)
-- key 的存活时间不超过一个窗口，避免冷门 key 永久占用内存
redis.call('PEXPIRE', key, window)
return {1, 0, limit - count - 1}
```

返回值是一个三元组 `{allowed, retry_after_ms, remaining}`：

- 放行：`{1, 0, limit - count - 1}`，最后一项是本次请求之后窗口内的剩余额度；
- 拒绝：`{0, 距最早请求滑出窗口还需多少毫秒, 0}`，`retry` 用最早那条记录的时间戳 + 窗口长度 − 当前时间计算，至少为 1 毫秒。

Rust 侧通过 `redis::Script` 调用（自动优先 `EVALSHA`，脚本不存在时回退 `EVAL` 并缓存，减少每次传输脚本正文的开销）：

```rust
let mut conn = state.redis.clone();
let result: Result<(i64, i64, i64), _> = redis::Script::new(SLIDING_WINDOW_SCRIPT)
    .key(&key)
    .arg(now_ms)
    .arg(window_ms)
    .arg(i64::from(limit))
    .arg(member)
    .invoke_async(&mut conn)
    .await;
```

**两种身份与 Key 设计**：

| 中间件 | 适用范围 | 身份（identity） | Key | 默认阈值（`config/default.toml`） |
|---|---|---|---|---|
| `auth_rate_limit` | `/auth/*` | 客户端 IP | `bookhub:ratelimit:auth:ip:{ip}` | 10 次 / 60 秒 |
| `api_rate_limit` | 其余业务接口 | 登录用户 `sub`；否则 IP | `bookhub:ratelimit:api:user:{uuid}` 或 `…:ip:{ip}` | 120 次 / 60 秒 |

`api_rate_limit` 尝试解析 Bearer access token（复用 `jwt::decode_access_token`），有效则按用户限流——这样同一个办公室 NAT 后面的多个读者互不影响；无效或未携带令牌则退回按 IP 限流，保护公开接口。`auth_rate_limit` 一律按 IP，因为认证接口本身就是“还没有可信身份”的入口。

客户端 IP 的获取（`client_ip`）：优先 `X-Forwarded-For` 第一段，其次 `X-Real-IP`，最后回退 `127.0.0.1`。**注意**：`X-Forwarded-For` 可以被客户端伪造，只有当服务部署在可信反向代理（Nginx / 网关）后面、由代理覆盖写入该头时才可信；直接暴露公网时应该改用 `ConnectInfo<SocketAddr>` 的 TCP 对端地址。

**响应头与错误信封**：

- 放行：透传响应并附加 `x-ratelimit-limit`、`x-ratelimit-remaining`；
- 拒绝：返回 429，响应体与全站错误信封一致：

```json
{ "error": { "code": "RATE_LIMITED", "message": "请求过于频繁，请稍后再试", "details": null } }
```

同时带 `Retry-After: <秒>`（由 `retry_after_ms` 向上取整）、`x-ratelimit-limit`、`x-ratelimit-remaining: 0`，方便客户端/网关退避重试。

**Redis 故障时的降级**：Lua 执行失败（Redis 宕机、超时）时记录 warn 并**放行请求**（fail-open）。限流是为了保护系统，不应该在 Redis 抖动时把全站 API 变成 503；如果业务要求“宁可拒绝也不放行”（fail-closed），改一行返回 429/503 即可，这是需要明确写进设计文档的取舍。

配置项（`src/config.rs` 新增 `RateLimitSection`，启动期校验阈值与窗口均大于 0）：

```toml
[rate_limit]
auth_limit = 10
auth_window_secs = 60
api_limit = 120
api_window_secs = 60
```

---

## 19.4 审计中间件：成功写操作自动落库

第 12 章建好的 `audit_logs` 表终于派上用场：

```sql
CREATE TABLE audit_logs (
    id            UUID PRIMARY KEY,
    actor_id      UUID REFERENCES users(id) ON DELETE SET NULL,
    actor_name    VARCHAR(64) NOT NULL DEFAULT '',
    action        VARCHAR(64) NOT NULL,
    resource_type VARCHAR(32) NOT NULL,
    resource_id   VARCHAR(64),
    detail        JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

### 19.4.1 中间件流程

`modules/audit/middleware.rs` 的 `audit_middleware`：

1. **只看写方法**：`GET`/`HEAD` 直接放行；只处理 `POST`/`PUT`/`PATCH`/`DELETE`。
2. **提前抓取元信息**（请求体之后会被消费、`request` 会移交给 `next.run`）：完整路径、`Authorization` 头、`x-request-id` 头。
3. **调用 `next.run(request).await` 拿到响应**；
4. **只审计 2xx**：4xx（校验失败、403、404、409……）和 5xx 说明操作没有生效，不产生审计记录；
5. **解析操作者**：从 Bearer token 解出 `claims.sub`，再查一次 `users.username` 填入 `actor_name`（令牌里只有 `sub` 和 `role`）；无令牌或令牌无效记为 `actor_id = NULL, actor_name = "anonymous"`（覆盖注册/登录这类匿名写操作）；
6. **解析资源**：`parse_resource(path)` 提取资源类型与资源 id；
7. **写入审计表**：失败只 `tracing::warn!`，绝不影响已经成功的业务响应（审计失败不能把 201 变成 500）。

**完整路径从哪来？** 嵌套路由（`.nest("/api/v1", api_v1)`）内部拿到的 `request.uri()` 可能已被剥离 `/api/v1` 前缀。Axum 在顶层 `Router` 进入时会把原始 URI 放进 `OriginalUri` 扩展，中间件优先读它：

```rust
let full_path = request
    .extensions()
    .get::<OriginalUri>()
    .map(|uri| uri.0.path().to_owned())
    .unwrap_or_else(|| request.uri().path().to_owned());
```

`parse_resource` 的规则（带单元测试）：

| 完整路径 | resource_type | resource_id |
|---|---|---|
| `/api/v1/authors` | `authors` | `NULL` |
| `/api/v1/books/{uuid}` | `books` | `{uuid}` |
| `/api/v1/books/{uuid}/cover` | `books` | `{uuid}` |
| `/api/v1/copies/{uuid}/status` | `copies` | `{uuid}` |
| `/api/v1/auth/register` | `auth` | `NULL`（`register` 不是 UUID） |

`action` 为 `"{METHOD} {resource_type}"`，例如 `POST authors`、`PUT books`、`DELETE copies`；`detail` 是 JSONB：

```json
{ "method": "POST", "path": "/api/v1/authors", "status": 201, "request_id": "audit-req-001" }
```

**刻意不记录请求体**：登录/注册/改密码的请求体里可能包含密码，审计表不应成为敏感信息泄露源；需要追踪请求细节时用 `request_id` 关联应用日志（第 22 章会做结构化日志）。

### 19.4.2 管理员查询接口

`GET /api/v1/admin/audit-logs`（`AdminUser`）：

| 查询参数 | 说明 |
|---|---|
| `actor_id` | 按操作者用户 id 过滤 |
| `action` | 按动作精确过滤，如 `PUT books`（URL 编码为 `PUT%20books`） |
| `resource_type` | 按资源类型过滤，如 `books`、`loans`、`auth` |
| `page` / `page_size` | 分页，沿用 `PageQuery::normalized`（`page_size` 1~50） |

返回 `PageResponse<AuditLogResponse>`，按 `created_at DESC, id DESC` 排序；`detail` 是反序列化后的 JSON 对象（SQLx `sqlx::types::Json<Value>` 与 JSONB 互转）。

---

## 19.5 测试：真实 Redis、真实中间件栈

### 19.5.1 测试夹具的调整

`tests/common/mod.rs` 里原有的 `test_state_with` 现在会**放宽限流阈值**（`auth_limit = api_limit = 1_000_000`）：所有测试共享同一台 Redis，而用例里的注册/登录请求都来自回环 IP，如果不放宽，跑完一套测试的几十次认证请求就会触发默认的 10 次/分钟限制。专门验证限流的测试通过新增的 `test_state_with_config(pool, config)` 传入自定义小阈值，其它用例保持原有行为。

> 这是写限流测试时踩到的真实问题：最初的 `api_routes_are_rate_limited_per_user` 在“匿名按 IP 限流”那一段直接收到 429——因为其它用例用宽松配置写进 `bookhub:ratelimit:api:ip:127.0.0.1` 的 ZSET 记录还在窗口内（key 与阈值无关，只是配置里 limit 更大）。解决办法是测试用 `unique_ip()` 生成每次运行都不同的 `X-Forwarded-For` 身份，与其他用例彻底隔离。

### 19.5.2 限流测试（`tests/rate_limit.rs`）

- `auth_routes_are_rate_limited_by_client_ip`：`auth_limit=2`、窗口 1 秒。同一 IP 前两次登录失败进入业务逻辑返回 401（第二次响应头 `x-ratelimit-limit=2`、`x-ratelimit-remaining=0`）；第三次返回 429、`error.code=RATE_LIMITED`、`Retry-After=1`；换一个 IP 仍返回 401；`sleep(1100ms)` 后原 IP 恢复，`x-ratelimit-remaining=1`——验证了窗口滑过后旧记录被 Lua 清理。
- `api_routes_are_rate_limited_per_user`：`api_limit=3`、窗口 60 秒。alice 的 `GET /users/me` 前三次剩余额度依次为 2、1、0，第四次 429 且带 `Retry-After`；bob 的令牌是独立身份，不受影响，剩余额度 2；直接检查 Redis 中 `bookhub:ratelimit:api:user:{alice_id}` 的 TTL 在 `1..=60` 内；未登录请求用独立 `X-Forwarded-For` IP 同样 3 次后 429，换 IP 重新放行。

### 19.5.3 审计测试（`tests/audit.rs`）

`audit_records_successful_writes_and_admin_can_query` 覆盖了整条链路：

- 管理员创建作者时显式带 `x-request-id: audit-req-001`，随后按 `resource_type=authors` 过滤查询：恰好 1 条，`actor_id` 是管理员 id、`actor_name="admin"`、`action="POST authors"`、`resource_id` 为 `null`、`detail.path="/api/v1/authors"`、`detail.status=201`、`detail.request_id="audit-req-001"`；
- 发送缺少字段的 `POST /authors` 得到 422，查询结果仍只有 1 条——**失败写操作不入审计**；
- 管理员建书、入库副本、`PUT /books/{id}` 更新：按 `action=PUT books` 过滤得到 1 条，`resource_id` 正好是图书 UUID（路径中的子资源被正确跳过）；
- 普通读者借书：`resource_type=loans` 查到 `actor_name="alice"`、`action="POST loans"`；失败的借书（图书不存在 → 404）不增加记录；
- 认证接口的注册/登录记入 `resource_type=auth`，`actor_id=null`、`actor_name="anonymous"`；
- 分页参数生效；普通用户访问审计接口 403，未登录 401。

---

## 19.6 C++ 对照

| 概念 | C++ 做法 | 本章 Rust / Axum 实现 |
|---|---|---|
| 中间件链 | Servlet Filter / 手写责任链，或 Nginx `limit_req` 模块 | `axum::middleware::from_fn_with_state` + `route_layer` 按路由组装；状态通过 `State<AppState>` 注入 |
| 原子限流 | 单进程内 `std::mutex` + `std::unordered_map`；多实例需借助 Redis 但常拆成多条命令 | 一段 Lua 脚本在 Redis 内原子执行“清理 + 计数 + 写入 + 过期”，`redis::Script` 自动 `EVALSHA` |
| 限流算法 | 固定窗口 `INCR`/`EXPIRE` 或令牌桶结构体 | 滑动窗口日志 ZSET：score 存时间戳，`ZREMRANGEBYSCORE` 清理，`ZCARD` 计数 |
| 审计 | AOP 切面或基类模板方法里手写日志 | 审计中间件读取 `OriginalUri`、JWT、`x-request-id`，在 `next.run` 之后按 2xx 条件写表 |
| 失败降级 | try/catch 包住 Redis 调用，决定 fail-open 还是 fail-closed | 限流脚本出错 warn + 放行；审计写库出错 warn 但不改变响应，均不引入 `?` 中断主流程 |

---

## 19.7 常见坑

1. **固定窗口的临界突刺**：`INCR` 计数在窗口边界可以让两倍流量通过；要精确就上滑动窗口或令牌桶。
2. **非原子操作限流**：先 `ZCARD` 再 `ZADD` 分两条命令，高并发下会突破阈值；必须用 Lua 或 `MULTI/EXEC` + `WATCH`（本场景 Lua 更简洁高效）。
3. **限流 key 不设过期**：窗口结束后 ZSET 仍残留空 key 或旧成员；Lua 里 `PEXPIRE key window` 保证 key 自然回收。
4. **无条件信任 `X-Forwarded-For`**：客户端可伪造该头绕过 IP 限流；仅当流量必经可信代理并覆盖该头时才可用，否则用 TCP 对端地址。
5. **限流依赖故障拖垮全站**：Redis 不可用时如果直接返回 500，限流器就成了单点。明确选择 fail-open（本章，保证可用性）或 fail-closed（安全优先），并记录 warn 便于告警。
6. **`route_layer` 与 `layer` 混淆**：`route_layer` 只作用于已匹配路由，适合业务中间件；`layer` 连 404 fallback 也会经过。
7. **嵌套路由里读到被剥离的路径**：`.nest()` 内部 `request.uri()` 可能不含 `/api/v1` 前缀；使用 `OriginalUri` 扩展获取原始完整路径。
8. **审计中间件与限流顺序**：审计放在外层、只记录 2xx，被限流拒绝的 429 自动被排除；如果顺序反了，就会出现“请求被拒绝但审计表记了一笔成功操作”的误导记录。
9. **审计表存请求体**：密码、令牌、个人隐私会进入长期保留的审计表；只存元信息 + `request_id`，细节查日志。
10. **审计写失败让业务失败**：审计是旁路记录，数据库审计表故障不应把成功的写操作变成 500；记录 warn 并考虑重试/补偿。
11. **测试之间共享 Redis 限流桶**：同一个 IP 身份、同一个 Redis，用例之间会互相消耗额度；测试配置放宽阈值，专门的限流测试使用唯一 `X-Forwarded-For` 隔离身份。

---

## 19.8 小结与练习

本章给 BookHub 装上了两道横切防线：

- `rate_limit.rs`：Redis ZSET + Lua 原子滑动窗口，认证接口按 IP（默认 10 次/分）、业务接口按登录用户优先否则 IP（默认 120 次/分），响应返回标准化 429 与 `Retry-After` / `X-RateLimit-*` 头，Redis 故障时 fail-open；
- `routes.rs`：`users::routes` 拆成 `auth_router` / `me_router`，用 `route_layer` 按组装配限流，再在最外层挂审计中间件；
- `modules/audit`：成功写操作自动落 `audit_logs`（操作者从 JWT 解析并补查用户名、资源类型/id 从 `OriginalUri` 提取、detail 含 request_id 且不含请求体），管理员可按操作者/动作/资源类型分页查询；
- 测试覆盖了限流阈值、剩余额度头、窗口滑动恢复、用户与 IP 身份隔离，以及审计记录字段、失败写不入库、过滤分页与权限。

**练习**

1. 给 `GET /api/v1/books/hot` 单独设置更严格的限流（例如每用户 30 次/分），提示：为 `api_rate_limit` 增加按路径前缀选择配置的规则或在路由组上再包一层中间件。
2. 把限流窗口从 ZSET 改为令牌桶 Lua 实现（`HMGET tokens last_refill` + `HSET`），对比两者在“允许突发”与内存占用上的差异。
3. 为审计日志增加时间范围过滤（`from` / `to`）与 `GET /api/v1/admin/audit-logs/{id}` 详情接口。
4. 实现第 18 章遗留的“校验 token 再删锁”：用一段 Lua 比较 `GET lock_key == token` 后再 `DEL`，替换 `cache::del(&state.redis, &lock_key)` 并说明它解决的误删场景。
5. 给审计中间件增加“排除列表”（例如 `/auth/login` 不记录），并补一个测试验证排除生效。
6. 思考题：如果把限流阈值配置成 `api_limit = 120` 而 Redis 里已经存在大量不同 IP 的限流 key，如何评估内存占用？请结合每 key 最多 `limit` 个 ZSET 成员、`PEXPIRE` 自动回收与监控指标给出估算方法。

下一章进入 API 工程化：统一响应与错误码规范、分页与幂等键（`Idempotency-Key`），为 OpenAPI、可观测性和后台任务打下契约基础。
