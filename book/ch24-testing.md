# 第 24 章 质量保障：测试策略与工程实践

从第 12 章开始，我们每写一个模块就同步写测试。到第 23 章结束时，BookHub 已经积累了 80 多个测试，覆盖注册登录、借阅并发、预约排队、缓存一致、限流审计、幂等、OpenAPI、可观测性与后台任务。但「有很多测试」不等于「有可靠的测试体系」——如果测试随机失败、相互污染、只测实现细节，它们反而会成为负担。

本章不新增业务功能，而是站在工程角度系统梳理 BookHub 的测试体系：

- 测试如何分层，每一层该测什么、不该测什么？
- 如何隔离数据库、Redis、时间、网络与进程级全局状态，让测试可并行、可重复？
- 如何用**属性测试**发现人工样例想不到的边界 Bug？
- 如何用**契约测试**守护 API 约定？
- 如何用 `cargo-nextest`、`cargo-llvm-cov` 等工具提升测试效率与可观测性？

## 本章目标

- 掌握测试金字塔在 Rust 后端项目中的落地方式：单元测试、集成测试、属性测试、契约测试、并发测试
- 理解 `#[sqlx::test]` 的隔离机制，以及 Redis、时间、全局状态在并行测试中的处理手法
- 学会用 `proptest` 写属性测试，并亲历一个由属性测试发现的真实边界 Bug
- 建立统一错误信封的契约测试与 OpenAPI 契约测试
- 掌握 `cargo-nextest` 配置与 `cargo-llvm-cov` 覆盖率实践
- 总结测试编写规范、反模式与稳定性治理

## 本章对应代码

| 文件 | 变更 |
|---|---|
| `bookhub/tests/property.rs` | 新增 6 个属性测试（罚金计算、幂等指纹、分页、TTL 抖动、traceparent 往返） |
| `bookhub/tests/errors.rs` | 新增 4 个错误契约测试（校验、认证、404/409、403 统一信封） |
| `bookhub/src/modules/loans/model.rs` | 修复属性测试发现的亚秒级逾期罚金 Bug |
| `code/.config/nextest.toml` | `cargo-nextest` 配置（超时、失败继续、CI 重试） |
| `code/Cargo.toml`、`bookhub/Cargo.toml` | 新增 `proptest` 开发依赖 |

## 24.1 测试金字塔与 BookHub 测试盘点

### 24.1.1 分层原则

```text
        ╱╲          端到端 / 冒烟（少量）：真实部署后验证关键路径
       ╱  ╲
      ╱ 契约 ╲      契约测试：错误信封、OpenAPI 文档与实际行为一致
     ╱────────╲
    ╱ 集成测试 ╲    集成测试：oneshot 走完整路由栈 + 真实 PostgreSQL / Redis
   ╱────────────╲
  ╱   属性测试   ╲  属性测试：纯函数、核心算法的不变量与边界
 ╱────────────────╲
╱     单元测试     ╲ 单元测试：单个函数 / 类型的小逻辑，零外部依赖
```

越靠底层越快、越稳定、定位越准确；越靠上层越接近真实用户路径，但越慢、越容易受环境波动影响。Rust 的 `#[cfg(test)] mod tests` 单元测试编译进库/二进制内部，可以访问私有项；`tests/*.rs` 每个文件是一个独立测试 crate，只能访问公开 API，天然适合集成测试。

### 24.1.2 现有测试资产盘点

运行 `cargo test -p bookhub` 会看到以下测试分布（共 83 个测试 + 1 个忽略的文档测试）：

| 测试文件 | 数量 | 层次 | 主要覆盖内容 |
|---|---:|---|---|
| `src/**` 内联单元测试 | 19 | 单元 | 错误信封与校验、JSON 配置解析、罚金计算、缓存 key 与 TTL 抖动、指纹与幂等 key、限流 IP 解析、审计资源路径解析、traceparent 解析、日志格式解析 |
| `tests/health.rs` | 3 | 集成 | `/health/live`、`/health/ready`、全局请求 ID / CORS / 压缩中间件 |
| `tests/users.rs` | 7 | 集成 | 注册登录、密码哈希、刷新令牌旋转与注销、用户禁用、错误密码统一提示 |
| `tests/auth.rs` | 4 | 集成 | JWT 过期 / 篡改、刷新令牌、`/users/me` 鉴权 |
| `tests/books.rs` | 4 | 集成 | 图书 CRUD、排序筛选分页、权限、封面上传校验 |
| `tests/cache.rs` | 3 | 集成 | 详情缓存命中与失效、负缓存、热榜排序与缓存、并发读回源锁 |
| `tests/db.rs` | 3 | 集成 | 迁移、约束与索引、连接池健康 |
| `tests/loans.rs` | 6 | 集成 + 并发 | 借还全生命周期、10 并发借 3 副本、规则与罚金、续借、副本状态、权限校验 |
| `tests/reservations.rs` | 3 | 集成 + 并发 | 排队与入队校验、取消顺延、还书触发的预约联动 |
| `tests/reviews.rs` | 2 | 集成 | 评价增删改与评分聚合 |
| `tests/middleware.rs` | 2 | 集成 | 请求 ID 透传、未知路由行为 |
| `tests/rate_limit.rs` | 2 | 集成 | 认证按 IP 限流窗口、业务接口按用户/匿名 IP 限流与响应头 |
| `tests/audit.rs` | 1 | 集成 | 写操作审计入库、匿名记录、失败请求不审计、筛选与权限 |
| `tests/idempotency.rs` | 4 | 集成 | 重放同响应、Key 复用冲突、失败释放占位、处理中冲突、身份隔离 |
| `tests/openapi.rs` | 3 | 契约 | 路径 / 操作 / Schema 数量与内容、Swagger UI 资源与配置 |
| `tests/metrics.rs` | 2 | 集成 | `/metrics` 格式、路由模板标签防基数、业务计数器 |
| `tests/otel.rs` | 1 | 集成（假外部依赖） | 假 OTLP collector 捕获导出与 `traceparent` 传播 |
| `tests/jobs.rs` | 4 | 集成 | 逾期扫描（幂等 + 咨询锁）、预约清理顺延、统计聚合（幂等 + 锁）、管理员总览接口 |
| `tests/errors.rs` | 4（本章新增） | 契约 | 400/401/403/404/409 统一错误信封 |
| `tests/property.rs` | 6（本章新增） | 属性 | 罚金、指纹、分页、TTL 抖动、traceparent 往返 |

盘点带来的观察：

1. **集成测试是主力**：BookHub 的大部分价值在于「路由 + 中间件 + 事务 + 数据库约束 + Redis」的协作，单靠单元测试无法证明并发正确性；
2. **没有使用 Mock 数据库 / Mock Redis**：全部集成测试连真实 PostgreSQL 与 Redis（Docker Compose），避免「Mock 通过、生产翻车」；
3. **每个集成测试文件是独立进程**：Rust 测试框架为每个 `tests/*.rs` 编译一个独立二进制，进程级全局状态（Prometheus 注册表、tracing 全局订阅者）按文件隔离，这对第 22 章的可观测性测试很关键。

## 24.2 测试基础设施与隔离手法

### 24.2.1 `tests/common/mod.rs`：公共夹具

```rust
pub fn load_test_config() -> AppConfig { /* 读取 config/default.toml */ }

fn relax_rate_limit(config: &mut AppConfig) {
    config.rate_limit.auth_limit = 1_000_000;
    config.rate_limit.api_limit = 1_000_000;
}

pub async fn test_state_with_config(pool: PgPool, config: AppConfig) -> AppState { ... }
pub async fn test_state_with(pool: PgPool) -> AppState { ... }   // #[sqlx::test] 注入 pool 时使用
pub async fn test_state() -> AppState { ... }                    // 不访问 DB 的测试（惰性连接池）
```

三个关键约定：

- **默认放宽限流**：绝大多数业务测试不想被限流干扰，因此 `test_state_with` 把阈值设为 1,000,000；限流测试显式用 `test_state_with_config` 注入小阈值；
- **`test_state_with` 接收 `#[sqlx::test]` 注入的独立连接池**；
- **`test_state` 使用惰性连接池**：健康检查、中间件、OpenAPI、OTel 等不访问数据库的测试无需创建测试库，启动更快。

### 24.2.2 数据库隔离：`#[sqlx::test]`

`#[sqlx::test]` 是 sqlx 提供的测试宏，工作机制：

1. 读取 `DATABASE_URL`；
2. 为每个测试创建独立临时数据库（基于迁移脚本建表）；
3. 把绑定好该测试数据库的 `PgPool` 注入测试函数参数；
4. 测试结束后清理临时数据库。

带来的好处是**测试之间数据库完全隔离**，因此可以放心并行运行：

- 每个测试都能用固定用户名 `admin`、`alice`，不会互相冲突；
- 不需要清表、不需要事务回滚技巧；
- 测试真实执行迁移脚本，迁移写错会立刻暴露。

代价是每个用例要建库 + 跑迁移，有一定耗时；测试文件内并行执行能显著缩短总时间（BookHub 全套 83 个测试在本地约 40~60 秒）。

### 24.2.3 Redis 隔离：共享实例下的防串扰

测试共用同一台 Redis（`redis://127.0.0.1:6379`），且不会为每个测试清空 Redis，因此要避免键冲突：

- **刷新令牌、缓存、幂等键**：都包含用户 UUID、图书 UUID、请求指纹等随机/唯一成分，不同测试天然不冲突；
- **限流键**按 IP 或用户 ID 组织。`tests/rate_limit.rs` 中所有匿名请求都构造唯一 IP 头，避免命中其他测试残留的窗口计数：

```rust
fn unique_ip() -> String {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("10.{}.{}.{}", (n / 65536) % 256, (n / 256) % 256, n % 256)
}
```

- **metrics 测试**：同一测试二进制内全局 Prometheus 注册表共享；`tests/metrics.rs` 的断言采用「相对增量」（借阅前后对比计数器 +1），而不是写死绝对值为 1，从而对并行测试安全；
- 热榜缓存测试会先删除对应热榜 key，避免前一次运行残留影响。

### 24.2.4 时间与环境的确定性

测试里最容易制造不稳定性的就是「睡一会儿」和「依赖当前时间」。BookHub 的原则是**能改数据时间就不 sleep**：

- 测试逾期罚金：直接用 SQL 把 `due_at` 改到过去，例如
  `now() - interval '2 days 12 hours'`，而不是创建借阅后真的等两天；
- 测试预约过期：插入 `expires_at = now() - interval '1 hour'` 的预约；
- 测试统计聚合：固定日期 `2026-01-15`，显式绑定带 UTC 时区的时间戳；
- 时区与时钟：数据库 `now()` 与宿主 `Utc::now()` 可能有毫秒级偏差，测试时间边界要留足余量（早期罚金测试恰好卡在 2 天整边界出现过偶发失败，后来把偏移改成 2 天 12 小时彻底消除）；
- 必须等待真实时间流逝的场景（限流滑动窗口过期）把窗口调小到 1 秒并只 sleep 1.1 秒，集中在一个测试里。

### 24.2.5 HTTP 集成测试：`oneshot`

所有集成测试用 `tower::ServiceExt::oneshot` 直接驱动 `build_router(state)`，不绑定真实端口：

```rust
let response = build_router(state.clone()).oneshot(request).await.unwrap();
```

它完整经过全部中间件与路由（限流、审计、幂等、指标、TraceLayer），但没有端口冲突和网络开销。注意两点：

1. **每次请求都重新 `build_router`**：构造开销很小，且路由本身无状态（状态在 `AppState`），可避免跨请求的意外复用；
2. **必须读空响应体**：`axum::body::to_bytes(response.into_body(), usize::MAX).await`。除了断言 JSON 外，第 22 章的 `TraceLayer` 要等响应体流结束才关闭 span，OTel 测试若不读 body 会一直等不到导出。

### 24.2.6 外部依赖替身：假 OTLP Collector

对于「需要观察出站行为」的场景，BookHub 在测试进程内起了一个极简 TCP 服务器（`tests/otel.rs`）冒充 Jaeger Collector：

- 解析 HTTP 请求行、头与 `Content-Length`；
- 保存请求体和路径；
- 返回 `200 OK`。

这比 Mock 库更轻量、更真实（验证了序列化协议与 HTTP 传输），而且不需要启动任何容器。原则：**内部依赖用真实组件，外部边界用最小假实现**。

## 24.3 属性测试：让随机输入找 Bug

### 24.3.1 从样例测试到性质描述

传统单元测试是「给定输入 A，断言输出 B」。属性测试换一种问法：

> 对**任意合法输入**，某个性质是否永远成立？

例如罚金函数 `compute_fine(due_at, end, daily)`，与其枚举几个时间点，不如描述性质：

- 非负；
- `end <= due_at` 时为 0；
- `end > due_at` 时 = 向上取整的逾期天数 × 日罚金；
- 随时间单调不减。

`proptest` 会生成成百上千组随机输入验证这些性质；一旦失败，会自动把输入**收缩（shrink）**到最小反例，并打印出来作为回归用例。

### 24.3.2 一个被属性测试抓出来的真实 Bug

`compute_fine` 原先的实现是：

```rust
let overdue_seconds = (end - due_at).num_seconds();
let days = (overdue_seconds + 86_399) / 86_400;
days * daily_fine_cents
```

它看起来没问题，但 `num_seconds()` 会把亚秒部分**截断**：如果借阅刚刚逾期 0.5 秒，`end > due_at` 成立，但 `overdue_seconds == 0`，于是 `days = 0`，罚金算成 0！而数据库侧逾期扫描 SQL 使用 `CEIL(EXTRACT(EPOCH ...) / 86400.0)`，同样场景会算 1 天，两边口径不一致。

新增属性测试 `compute_fine_counts_subsecond_overdue_as_one_day`：

```rust
proptest! {
    #[test]
    fn compute_fine_counts_subsecond_overdue_as_one_day(nanos in 1_i64..1_000_000_000) {
        let due = fixed_due();
        let end = due + TimeDelta::nanoseconds(nanos);
        prop_assert_eq!(compute_fine(due, end, 100), 100);
    }
}
```

随机纳秒数立刻让旧实现失败。修复为基于完整 `TimeDelta` 判断余数：

```rust
pub fn compute_fine(due_at: DateTime<Utc>, end: DateTime<Utc>, daily_fine_cents: i64) -> i64 {
    if end <= due_at {
        return 0;
    }
    let overdue = end - due_at;
    let mut days = overdue.num_days();
    // 只要超过整天的部分还有哪怕 1 纳秒，也按多一天计；直接 num_seconds() 会漏掉亚秒级逾期
    if overdue - TimeDelta::days(days) > TimeDelta::zero() {
        days += 1;
    }
    days * daily_fine_cents
}
```

这个例子说明属性测试的价值：人工写用例时，我们习惯性构造「1 秒、1 天、2 天」这类整齐数字，恰好绕过了亚秒级边界。

### 24.3.3 本章新增的属性测试清单

`tests/property.rs` 共 6 个属性测试：

| 测试 | 性质 |
|---|---|
| `compute_fine_matches_ceiling_days_and_is_monotonic` | 任意日罚金、任意逾期时长（含纳秒）下罚金等于向上取整天数 × 日罚金、非负、单调不减 |
| `compute_fine_counts_subsecond_overdue_as_one_day` | 逾期 1ns~1s 都按 1 天计（回归用例） |
| `payload_fingerprint_is_deterministic_and_differs_on_change` | 指纹恒为 16 位小写十六进制、同输入确定、追加一个字节必然变化 |
| `page_query_normalization_invariants` | `page >= 1`、`page_size ∈ [1, 50]`、offset 公式一致 |
| `jittered_ttl_stays_in_bounds` | TTL 抖动始终落在 `[base, base + jitter]`；`jitter = 0` 返回 `base` |
| `trace_parent_roundtrip` | 任意非零 trace_id / span_id 与 flags 往返解析后字段完全一致 |

### 24.3.4 使用建议

- **适合属性测试的对象**：纯函数、算法、状态机不变量、序列化/解析往返、数值边界、数据变换；
- **不适合**：依赖真实数据库事务/并发/外部副作用的复杂流程（用集成测试更直接）；
- **注意输入域约束**：用 `prop_filter` / `prop_map` / 范围策略避免生成无意义输入，如本例中 trace_id 必须非零；
- **随机种子可复现**：proptest 失败时会把种子写入 `proptest-regressions/` 目录，提交到版本库即可稳定复现；
- **属性本身写错**会比实现错误更隐蔽：确保性质是业务不变量，而不是把实现逻辑原样再抄一遍。

## 24.4 契约测试：守护 API 约定

### 24.4.1 错误信封契约

第 11 章定义了统一错误响应格式，第 20 章把它写进 OpenAPI：

```json
{ "error": { "code": "VALIDATION_ERROR", "message": "请求参数校验失败", "details": { ... } } }
```

如果某天重构时某个 handler 返回了裸字符串或字段改名，前端与 SDK 就会崩溃。`tests/errors.rs` 用公共断言函数锁定契约：

```rust
async fn assert_error(
    state: &AppState,
    request: Request<Body>,
    expected_status: StatusCode,
    expected_code: &str,
) -> Value {
    let response = send(state, request).await;
    assert_eq!(response.status(), expected_status);
    // Content-Type 必须是 JSON
    // error.code 必须精确匹配
    // error.message 非空
    // error 对象必须包含 details 字段（可为 null）
}
```

覆盖场景：

- 请求校验失败：注册参数非法 → 400 `VALIDATION_ERROR`，且 `details` 中包含 `password`、`email` 字段级错误；
- 认证失败：缺少令牌 → 401 `MISSING_TOKEN`；错误凭据 → 401 `INVALID_CREDENTIALS`；
- 资源不存在：查询随机图书 → 404 `NOT_FOUND`；
- 冲突：重复注册 → 409 `USERNAME_TAKEN`；
- 权限不足：普通用户访问审计日志 → 403 `FORBIDDEN`。

契约测试只断言稳定契约（状态码、错误码、信封结构），**不断言完整 message 文案**——文案可以优化，错误码才是机器可依赖的接口。

### 24.4.2 OpenAPI 契约

`tests/openapi.rs` 检查的是「文档与实际实现一致」：

- 路径数（28）与操作数（42）精确匹配；
- 关键路径存在，借书接口声明了 `Idempotency-Key` 请求头与 `bearer_auth`；
- `components.schemas` 包含核心响应模型与 `PageResponse_*` 泛型 schema；
- 安全方案为 HTTP Bearer + JWT；
- Swagger UI 页面与初始化 JS 指向 `/api-docs/openapi.json`。

每当你新增或删除接口，这个测试会失败并提醒你同步更新 `openapi.rs`——它把「文档腐化」变成编译/测试阶段可发现的问题。

> 延伸：当前 axum 提取器自身的拒绝（如非法 JSON 语法、路径 UUID 格式错误、请求体超限）会返回 axum 默认的纯文本 400/413/422，不会经过 `AppError` 信封。这是 BookHub 已知的改进空间：可以通过自定义 extractor 或 fallback 服务把所有拒绝也包装成统一信封，本章练习会涉及。

## 24.5 并发与集成测试的设计要点

### 24.5.1 并发测试：`tests/loans.rs`

第 16 章的并发借阅测试是全书最有价值的测试之一：

```rust
// 10 个并发借阅请求竞争 3 个副本
let mut set = tokio::task::JoinSet::new();
for token in tokens {
    let state = state.clone();
    let book_id = book_id.clone();
    set.spawn(async move {
        let response = borrow(&state, &token, &book_id).await;
        let status = response.status();
        let body = json_body(response).await;
        (status, body)
    });
}
```

断言四个层面：

1. 恰好 3 个请求成功（201），7 个冲突（409 `NO_AVAILABLE_COPY`）；
2. 成功的 3 个请求拿到的 `copy_id` 互不相同；
3. 数据库里未归还借阅恰好 3 条；
4. 图书详情 `available_copies` 为 0。

它同时验证了应用层锁（用户/图书咨询锁）、数据库原子选副本（`FOR UPDATE SKIP LOCKED`）、部分唯一索引与缓存一致性，这类性质只有并发测试能覆盖。

### 24.5.2 幂等与外部调用的协作测试

`tests/idempotency.rs` 的四个测试构造了完整幂等状态机路径：

- 同 key 同请求重放：响应相同、数据库只有 1 条借阅、审计只记录 1 次；
- 同 key 不同请求体：409 `IDEMPOTENCY_KEY_REUSED`；不同用户同 key 互不影响；非法 key 被拒绝；
- 业务失败（如并发借空）后占位被清理，同 key 可重试；
- 直接在 Redis 写入 `processing` 记录，验证返回 409 `IDEMPOTENCY_IN_PROGRESS` 与 `Retry-After`。

### 24.5.3 并发测试编写建议

- 用 `tokio::task::JoinSet` 管理并发任务并收集结果，而不是 `join!` 固定数量；
- 断言**不变量**而不是调度顺序：比如「成功数 == 副本数」「无超借」「无重复副本」，不要断言哪个用户成功；
- 同时验证 HTTP 响应与数据库最终状态（双视角）；
- 如需要更强交错控制，可引入 `tokio::sync::Barrier` 让所有任务同时起跑；Rust 并发内存模型的极端验证可了解 `loom`（本书未使用）；
- 并发测试必须使用多线程运行时或确保 `await` 点足够交错；`#[sqlx::test]` 默认运行时下 IO await 也会交错，真实数据库连接池保证并发争用。

## 24.6 测试工具链

### 24.6.1 `cargo-nextest`

`cargo-nextest` 是比 `cargo test` 更现代、更快的测试运行器：每个测试在独立进程中运行、更好的输出、支持超时/重试/测试分组。

安装与运行：

```bash
cargo install cargo-nextest --locked
cd code
DATABASE_URL=postgres://bookhub:bookhub@localhost:5432/bookhub cargo nextest run -p bookhub
```

本章新增工作区配置 `code/.config/nextest.toml`：

```toml
[profile.default]
# 单个测试运行超过 60s 标记为 slow，超过 120s 强制终止，防止 CI 被挂起的用例拖死
slow-timeout = { period = "60s", terminate-after = 2 }
# 一个测试失败后继续跑完其他测试，便于一次看到全部失败
fail-fast = false

[profile.ci]
# CI 中允许重试一次，用于识别偶发不稳定用例；同时把失败输出完整打印
retries = 1
failure-output = "immediate-final"
```

常用命令：

```bash
# 只跑某个测试文件 / 某个测试
cargo nextest run -p bookhub --test jobs
cargo nextest run -p bookhub -E 'test(overdue_scan)'

# CI 配置
cargo nextest run -p bookhub --profile ci

# 列出测试而不运行
cargo nextest list -p bookhub
```

`cargo test` 的常用过滤：

```bash
DATABASE_URL=postgres://bookhub:bookhub@localhost:5432/bookhub cargo test -p bookhub --test loans -- --nocapture
cargo test -p bookhub --lib
```

> 注意：测试依赖 `DATABASE_URL`（重命名/建库需要权限），因此测试命令要像运行服务一样显式带上该环境变量（或从 `.env` 读取——`sqlx::test` 也会读取 `.env`）。

### 24.6.2 覆盖率：`cargo-llvm-cov`

```bash
rustup component add llvm-tools-preview
cargo install cargo-llvm-cov --locked

cd code
DATABASE_URL=postgres://bookhub:bookhub@localhost:5432/bookhub \
  cargo llvm-cov -p bookhub --html --output-dir target/coverage
# 生成 target/coverage/html/index.html
```

也可以按功能输出摘要：

```bash
DATABASE_URL=postgres://bookhub:bookhub@localhost:5432/bookhub \
  cargo llvm-cov -p bookhub --summary-only
```

怎么看覆盖率：

- **行覆盖率 ≠ 质量**：100% 覆盖但没有任何断言也能「刷满」覆盖率；
- 关注**分支与错误路径**是否被覆盖：BookHub 很多错误分支（409、403、缓存失效失败兜底）都有专门测试；
- 覆盖率更适合发现「完全没测过的新模块」，而不是作为唯一 CI 门禁；建议先设一个团队基线并关注下降趋势；
- `#[cfg(test)]` 单元测试代码默认不计入或单独统计，具体以工具配置为准。

### 24.6.3 其它可选工具

| 工具 | 作用 | 适用场景 |
|---|---|---|
| `cargo-mutants` | 变异测试：自动修改源码（如把 `<` 改 `<=`）并检查测试能否发现 | 评估关键模块（罚金、并发、幂等）测试强度 |
| `insta` | 快照测试（Snapshot Testing） | 稳定大型 JSON 响应或 CLI 输出；BookHub 目前用显式字段断言，暂未引入 |
| `criterion` | 基准测试（Benchmark） | 第 25 章性能章节使用 |
| `cargo-fuzz` | 覆盖率引导的模糊测试 | 解析器（如自定义协议/文件格式），BookHub 可对 traceparent 解析器做 fuzz |
| `loom` | 并发模型检查 | 极少数手写无锁并发结构；普通业务用集成并发测试足够 |

## 24.7 测试编写规范与反模式

### 24.7.1 命名与结构

- 测试名即文档：`concurrent_borrows_never_exceed_copies`、`borrow_and_return_update_business_metrics` 让人不看实现就知道验证什么；
- 推荐 AAA（Arrange-Act-Assert）或「准备 → 执行 → 断言」三段式，必要时加注释分段；
- 每个测试聚焦一个行为；一个测试里堆 50 个断言通常意味着应该拆分（完整生命周期测试可以适度聚合，但断言要按步骤组织）。

### 24.7.2 测试数据构造

当前各测试文件都各自定义了 `register_and_login`、`create_book` 等辅助函数，存在重复。随着测试规模增长，建议收敛到 `tests/common/`：

```rust
// 规划中的共享构造器（Builder 风格）
pub struct TestBook { pub id: Uuid, pub copies: Vec<Uuid> }

impl TestApp {
    pub async fn admin(&self) -> String { ... }
    pub async fn member(&self, name: &str) -> String { ... }
    pub async fn book_with_copies(&self, title: &str, copies: usize) -> TestBook { ... }
}
```

原则：

- 构造器只负责「快速造出合法前置状态」，业务规则仍由被测接口施加；
- 默认值合理，允许按需覆盖字段；
- 测试中需要特殊状态（如「已过期的预约」）优先用 SQL 直接准备，清晰且快。

### 24.7.3 常见反模式

1. **测试实现细节**：断言私有函数调用次数、内部缓存 key 命名等，一重构就挂。应断言外部可观察行为（HTTP 响应、数据库状态、指标输出）。
2. **过度 Mock**：Mock 数据库把 SQL 约束、隔离级别、锁都绕过了，并发 Bug 一个都测不出来。BookHub 用真实 PostgreSQL / Redis，只在外部协议边界（OTLP collector）做假实现。
3. **测试间共享可变状态**：共用固定用户名/固定 IP/固定 Redis key 导致并行时随机互斥。用 `#[sqlx::test]` 隔离数据库、用唯一值造 Redis key。
4. **依赖 sleep**：能改数据时间就不 sleep；必须等待时用轮询条件 + 超时（如 OTel 测试用 `tokio::time::timeout` 等 collector 收包）。
5. **随机不稳定**：测试里的随机数要么用唯一值避免冲突，要么固定种子；属性测试失败后提交 `proptest-regressions/`。
6. **忘记读响应体**：不会影响普通 JSON 断言（`to_bytes` 已读），但在流式响应/OTel span 关闭/连接复用测试里会出问题。
7. **只测快乐路径**：BookHub 大量测试覆盖 400/401/403/404/409，错误路径与成功路径同样重要。
8. **忽略的测试越积越多**：`#[ignore]` 要注明原因与恢复条件，并在 CI 中定期跑 `-- --ignored`（本书只有 1 个文档测试被忽略，属于正常情况）。
9. **把全局初始化放进多个测试**：`tracing` 全局订阅者、Prometheus 注册表每个进程只能初始化/注册一次；`tests/otel.rs` 只有一个测试进程内初始化一次，就是这个原因。测试进程隔离（每文件一个二进制）是有意利用的边界。

## C++ 开发者对照

| 主题 | C++ 常见做法 | Rust / BookHub 做法 |
|---|---|---|
| 单元测试框架 | GoogleTest / Catch2 + CTest | 内置 `#[test]` + `cargo test`；`tests/*.rs` 集成测试 |
| 测试数据库 | 手写 fixture 建表/清表；SQLite 内存库 Mock | `#[sqlx::test]` 每用例独立 PostgreSQL 测试库，自动跑迁移 |
| Mock 框架 | GoogleMock | 优先真实依赖；外部协议边界手写最小假服务器（如假 OTLP collector） |
| 参数化 / 随机测试 | GTest `TEST_P` / 手写随机循环 | `proptest` 属性测试 + 自动收缩找最小反例 |
| 并发测试 | 多线程 + TSAN | `tokio::task::JoinSet` + 真实数据库约束；深入模型检查可用 `loom` |
| 覆盖率 | gcov / lcov / llvm-cov | `cargo-llvm-cov`（基于 LLVM 源码覆盖） |
| 测试运行器 | CTest / 自写脚本 | `cargo-nextest`（进程隔离、超时、重试、profile） |
| 内存/未定义行为检查 | ASan / UBSan / Valgrind | 借用检查器编译期拦截；运行时内存错误安全 Rust 几乎不可触发；并发数据竞争可用 Miri/loom 细化验证 |
| 契约测试 | 手写 JSON Schema 断言 / Postman | 统一错误信封断言 + OpenAPI 文档结构断言 |

心智转换：C++ 的测试经常要自己搭基础设施（测试框架、fixture、mock、隔离脚本）；Rust 把测试作为语言与 Cargo 的一等公民（内置测试属性、每个测试文件独立 crate、`cargo test` 统一入口），而 `sqlx::test`、`proptest`、`nextest` 补齐了数据库隔离、属性测试与运行器体验。

## 常见坑

1. **共享 Redis 键导致测试互相干扰**：匿名限流用固定 `127.0.0.1` 会踩到其他测试写入的窗口计数。用唯一 `X-Forwarded-For`、按测试生成唯一用户名/条码/UUID。
2. **把固定绝对值的指标断言写进共享进程**：Prometheus 注册表在同一测试二进制内全局共享，多个测试并发递增同一计数器；应断言前后增量或使用 `>=`。
3. **没有使用 `#[sqlx::test]` 却直接操作共享库**：并行测试会互相看到对方的数据。要么用 `#[sqlx::test]` 注入独立池，要么串行并清表。
4. **时间边界卡太紧**：容器与宿主机时钟有毫秒级偏差，`due_at = now() - interval '2 days'` 可能落在边界上产生偶发差异；留出明确余量（如 2 天 12 小时）或使用远小于判定粒度的偏移。
5. **测试用 `sleep` 等异步副作用**：调度/导出/重试类断言应使用带超时的等待（`tokio::time::timeout` + channel/条件轮询），既稳定又快。
6. **复用全局 subscriber / 注册表**：`tracing` 全局 subscriber 每个进程只能 `set_global_default` 一次，测试里重复初始化会 panic；把它隔离在单个测试二进制中。
7. **属性测试断言实现细节**：把 `compute_fine` 的公式原样复制到测试里，实现错了测试也跟着错；属性应表达独立可理解的不变量（单调性、边界、往返一致）。
8. **让 `proptest` 生成非法输入**：trace_id 全零、负的日罚金等非法域会让测试报假阳性失败；用范围策略和 `prop_filter` 限定输入域。
9. **只断言错误文案**：文案可改，错误码与信封结构才是契约；断言 `code`，对 `message` 只断言非空。
10. **`tests/otel.rs` 忘读响应体**：`TraceLayer` 的 span 在响应体结束才关闭，`oneshot` 返回后不消费 body 就关闭 Provider，collector 会一直接收不到 span。
11. **把 `#[ignore]` 当 TODO 垃圾桶**：被忽略的测试最终会腐烂；要么修好，要么删除，要么记录明确原因与跟踪 issue。

## 小结与练习

本章把 BookHub 的测试从「一堆用例」升级为**分层的质量保障体系**：

- 盘点 83 个测试的分层结构与职责：单元、集成、并发、契约、属性；
- 掌握 `#[sqlx::test]` 数据库隔离、Redis 唯一键、时间确定性、`oneshot` 与假 OTLP collector 等实践；
- 引入 `proptest` 属性测试，并通过属性测试发现并修复了 `compute_fine` 的亚秒级逾期边界 Bug；
- 新增错误信封契约测试，扩展 OpenAPI 契约测试；
- 配置 `cargo-nextest`，了解 `cargo-llvm-cov` 覆盖率流程与 `cargo-mutants` 等进阶工具；
- 总结 11 条常见坑与反模式。

练习：

1. 用 `proptest` 为 `compute_fine` 写一条新的性质：「`daily_fine_cents` 翻倍时，罚金恰好翻倍」（注意日罚金为 0 的边界）；再为 `parse_trace_parent` 写一条性质：任意在头部追加/删除字符的非法输入都不会 panic。
2. 为 axum 的提取器拒绝（非法 JSON、路径参数不是 UUID、请求体超过 2MB）设计统一错误信封方案：自定义 extractor 或 `Router::fallback` + `method_not_allowed_fallback`，并补充契约测试。
3. 将各测试文件重复的 `register_and_login` / `create_book` 等辅助函数抽取到 `tests/common/` 的 `TestApp` 构造器中，只迁移 `tests/jobs.rs` 与 `tests/errors.rs` 验证效果，并讨论共享辅助函数与测试可读性的平衡。
4. 安装 `cargo-nextest` 与 `cargo-llvm-cov`，运行 `cargo nextest run -p bookhub` 与 `cargo llvm-cov -p bookhub --summary-only`，找出覆盖率最低的模块，并补一个真实的边界测试（例如上传文件校验或配置校验）。
5. 尝试安装 `cargo-mutants`，对 `src/modules/loans/model.rs` 与 `src/idempotency.rs` 运行变异测试，看看哪些变异体没有被现有测试杀死，并补充测试。

下一章进入**性能优化**：用 `criterion` 建立基准、用 `EXPLAIN ANALYZE` 分析慢查询与索引、调优连接池与缓存命中率，并对 BookHub 做一个可量化的性能压测报告。
