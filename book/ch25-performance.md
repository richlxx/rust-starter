# 第 25 章 性能优化：基准、SQL 与压测

「提前优化是万恶之源」——但**在测量之后再优化**是每个后端工程师的必修课。BookHub 上线后，产品经理反馈「热榜页打开有点慢」，用户抱怨「搜索书名偶尔卡顿」，运维发现「数据库 CPU 偶尔飙到 80%」。凭直觉改代码往往事倍功半，甚至把正确性改坏。

本章建立一套可重复的性能工作流：

1. **测量**：用微基准（Criterion）盯住纯函数热点，用负载测试（oha / k6）看接口 P95/P99；
2. **定位**：用 `EXPLAIN (ANALYZE, BUFFERS)` 分析 SQL 执行计划，用指标（第 22 章）找出慢路由与资源瓶颈；
3. **优化**：索引优化、查询改写、连接池与运行时调优、缓存策略；
4. **验证**：用相同基准复测，确认收益且没有回归。

## 本章目标

- 建立正确的性能观：延迟分位数（P50/P95/P99）、吞吐、资源利用率的取舍
- 用 `criterion` 为 BookHub 热路径纯函数编写可重复的微基准，并读懂统计结果
- 读懂 `EXPLAIN (ANALYZE, BUFFERS)`，为高频查询设计正确的索引（含部分索引、组合索引、`pg_trgm` 模糊搜索索引）
- 通过真实实验对比索引前后的执行时间与执行计划
- 掌握连接池大小估算、Release 构建配置（LTO / codegen-units / strip）与运行时调优
- 学会用 `oha` / `k6` 对 BookHub 做负载测试，并设计压测方案与结果记录表
- 了解性能回归防护与火焰图等进阶分析工具

## 本章对应代码

| 文件 | 变更 |
|---|---|
| `bookhub/benches/hot_paths.rs` | Criterion 微基准：`compute_fine`、`payload_fingerprint`、`parse_trace_parent`、分页规范化、TTL 抖动 |
| `bookhub/migrations/0003_perf_indexes.sql` | 新索引：热榜借阅统计、预约过期任务部分索引、审计筛选组合索引、`pg_trgm` 模糊搜索 GIN 索引 |
| `code/Cargo.toml` | 新增 `criterion` 开发依赖、`[profile.release]` 与 `[profile.bench]` 配置 |
| `bookhub/Cargo.toml` | 注册 `[[bench]] name = "hot_paths" harness = false` |

> 本章不引入新的业务接口；优化集中在索引、基准与构建配置。

## 25.1 性能优化方法论

### 25.1.1 三个基本指标

| 指标 | 含义 | 为什么重要 |
|---|---|---|
| 延迟（Latency） | 一次请求耗时 | 用户体感取决于 **P95/P99**，平均值会被大量快请求稀释 |
| 吞吐（Throughput） | 每秒处理请求数（RPS/QPS） | 决定需要多少实例；延迟升高到一定程度吞吐会断崖下降 |
| 资源利用率 | CPU / 内存 / 连接池 / 磁盘 IO / 网络 | 找到系统瓶颈；通常应保留 30%~50% 余量应对突发流量 |

**平均延迟的陷阱**：99 个请求 10ms、1 个请求 5s，平均延迟约 60ms 看起来不错，但 1% 的用户在等待 5 秒。所以 BookHub 的 Prometheus 指标（第 22 章）用 Histogram 记录延迟，PromQL 计算 P95/P99：

```promql
histogram_quantile(0.95, sum by (le, path) (rate(bookhub_http_request_duration_seconds_bucket[5m])))
histogram_quantile(0.99, sum by (le, path) (rate(bookhub_http_request_duration_seconds_bucket[5m])))
```

### 25.1.2 优化闭环：先测量，再改，再验证

```text
发现慢 → 建立可复现的基准/压测场景 → 采样与分析（指标/trace/EXPLAIN/火焰图）
      → 提出假设 → 做最小改动 → 用同一基准复测 → 对比数据 → 保留或回滚
```

三条纪律：

1. **没有基准不改热路径**：优化前先有可量化的数字（微基准纳秒/微秒、压测 P95、SQL 执行时间）；
2. **一次只改一个变量**：同时改索引、连接池和代码，无法判断哪项有效、哪项引入回归；
3. **同时看正确性与副作用**：索引增加写入成本与存储；缓存降低一致性窗口；LTO 增加编译时间。

## 25.2 微基准：Criterion

### 25.2.1 为什么选 Criterion

Rust 生态的 `criterion` 类似 C++ 的 Google Benchmark，但提供更严格的统计方法：

- 自动预热（warm-up）与多次采样；
- 统计置信区间、异常值检测、噪声评估；
- 自动与上次结果对比（回归检测），生成 HTML 报告；
- 支持参数化（`bench_with_input`）与自定义测量循环。

我们在工作区加入 `criterion = "0.8"`，在 `bookhub/Cargo.toml` 注册 bench 目标：

```toml
[dev-dependencies]
criterion.workspace = true

[[bench]]
name = "hot_paths"
harness = false
```

### 25.2.2 基准代码

`bookhub/benches/hot_paths.rs` 覆盖请求路径上的纯函数（无需数据库与 Redis）：

```rust
use std::hint::black_box;
use std::time::Duration;

use bookhub::cache::jittered_ttl;
use bookhub::idempotency::payload_fingerprint;
use bookhub::modules::loans::model::compute_fine;
use bookhub::pagination::PageQuery;
use bookhub::telemetry::parse_trace_parent;
use chrono::{DateTime, TimeDelta};
use criterion::{Criterion, criterion_group, criterion_main};

fn bench_compute_fine(c: &mut Criterion) {
    let due = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let end = due + TimeDelta::days(3) + TimeDelta::hours(5);
    c.bench_function("compute_fine", |b| {
        b.iter(|| compute_fine(black_box(due), black_box(end), black_box(100)))
    });
}

fn bench_payload_fingerprint(c: &mut Criterion) {
    let body = serde_json::to_vec(&serde_json::json!({
        "book_id": "0193a1b2-7c3d-7e00-8000-000000000001",
        "note": "idempotent borrow request body"
    }))
    .unwrap();
    c.bench_function("payload_fingerprint/64B", |b| {
        b.iter(|| payload_fingerprint(black_box(&body)))
    });
}

fn bench_parse_trace_parent(c: &mut Criterion) {
    let header = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    c.bench_function("parse_trace_parent", |b| {
        b.iter(|| parse_trace_parent(black_box(header)))
    });
}

fn bench_page_normalized(c: &mut Criterion) {
    c.bench_function("page_query_normalized", |b| {
        b.iter(|| {
            let query = PageQuery {
                page: black_box(3),
                page_size: black_box(100),
            };
            query.normalized()
        })
    });
}

fn bench_jittered_ttl(c: &mut Criterion) {
    c.bench_function("jittered_ttl", |b| {
        b.iter(|| jittered_ttl(black_box(300), black_box(60)))
    });
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(30)
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_millis(900));
    targets =
        bench_compute_fine,
        bench_payload_fingerprint,
        bench_parse_trace_parent,
        bench_page_normalized,
        bench_jittered_ttl
}
criterion_main!(benches);
```

几个编写要点：

- **`std::hint::black_box`**：阻止编译器把被测调用常量折叠或优化掉（例如 `compute_fine` 输入固定、结果可提前算出）；同时防止跨迭代缓存优化。C++ 里对应 `benchmark::DoNotOptimize`；
- **`harness = false`**：关闭 Rust 内置 bench harness，把 `main` 交给 Criterion；
- **缩短测量时间**：本地快速迭代用 30 次采样、900ms 测量时间；正式对比可恢复默认（100 次 / 5 秒）以获得更小的置信区间；
- **只测纯逻辑**：数据库 / Redis / 网络属于 I/O 甚至环境噪声，放进微基准只会得到抖动巨大的数字，它们应该用集成基准或压测衡量。

### 25.2.3 运行与结果解读

```bash
cd code
cargo bench -p bookhub --bench hot_paths
# 若环境里出现卡在 `cargo metadata`（Criterion 0.8 会调用它寻找 target 目录，
# 在部分 CI / 容器中可能与父 cargo 的目录锁互等），显式指定目标目录即可：
CARGO_TARGET_DIR=$PWD/target cargo bench -p bookhub --bench hot_paths
```

本机（12 逻辑核 Linux，`rustc 1.101.0`，debug 符号关闭的 bench profile）实测结果：

| 基准 | 估计耗时（中位数） | 置信区间（p = 0.95） | 说明 |
|---|---:|---|---|
| `compute_fine` | **15.2 ns** | [14.8 ns, 15.4 ns] | 纯整数 / 时间差运算，约 30 个时钟周期 |
| `payload_fingerprint/64B` | **137.7 ns** | [137.5 ns, 138.1 ns] | 逐字节 FNV-1a + 格式化十六进制 |
| `parse_trace_parent` | **197.2 ns** | [197.1 ns, 197.2 ns] | W3C 头分割、十六进制校验与 OTel Context 构造 |
| `page_query_normalized` | **2.08 ns** | [2.08 ns, 2.08 ns] | 两次整数 clamp / max，直接被内联 |
| `jittered_ttl` | **54.6 ns** | [54.5 ns, 54.7 ns] | UUID v4 生成 + 取模 |

解读方式：

- Criterion 输出形如 `time: [13.2 ns 13.5 ns 13.9 ns]`，中间是点估计，左右是置信区间；关注**区间是否重叠**判断差异是否显著；
- 像 `compute_fine` 这种百纳秒以内的函数，单次调用成本远小于一次 PostgreSQL 往返（通常 0.2~2ms）与一次 Redis 往返（0.1~0.5ms）——这提醒我们：**别在纯函数上抠几十纳秒，先把 SQL 和网络往返优化好**；
- 带变化的基准（HTML 报告）会显示相对上一次的百分比变化，可作为性能回归检测。

常用参数：

```bash
# 保存基线并对比
cargo bench -p bookhub --bench hot_paths -- --save-baseline before
# （修改代码后）
cargo bench -p bookhub --bench hot_paths -- --baseline before

# 只跑某个基准函数
cargo bench -p bookhub --bench hot_paths -- compute_fine

# 打开 HTML 报告（含概率密度图、回归对比）
xdg-open target/criterion/report/index.html
```

### 25.2.4 Release / Bench 构建配置

微基准运行在 `bench` profile（优化级别与 release 相同），但我们在工作区根 `Cargo.toml` 做了权衡：

```toml
[profile.release]
# 体积与启动/运行性能兼顾：thin LTO + 单 codegen 单元 + 去除符号
lto = "thin"
codegen-units = 1
strip = true

[profile.bench]
# 基准测试保留优化但关闭 LTO，缩短编译等待
lto = false
codegen-units = 16
```

说明：

| 配置 | 作用 | 代价 |
|---|---|---|
| `lto = "thin"` | 跨 crate 内联与优化，通常带来 5%~20% 运行时提升 | 链接时间增加 |
| `codegen-units = 1` | 整个 crate 单编译单元，优化更充分 | 编译并行度下降 |
| `strip = true` | 去除符号，二进制体积显著减小、加载更快 | 生产崩溃栈需另存符号表（split debuginfo） |
| `[profile.bench] lto = false` | 基准迭代时不必等 LTO 链接 | 基准数字略低于最终 release（但用于相对比较已足够） |

`panic = "abort"` 可以进一步减小体积并消除展开表，但会失去 `catch_unwind` 能力、进程首 panic 即退出；Web 服务通常保留默认 `unwind` 以便中间件/框架处理异常，本书不开启。优化前请先确认瓶颈不在算法/IO/数据库，编译器选项只是最后一步。

## 25.3 SQL 与索引优化

### 25.3.1 如何读 `EXPLAIN (ANALYZE, BUFFERS)`

`EXPLAIN` 只显示估算计划，`EXPLAIN ANALYZE` 会真正执行并给出实际行数、循环次数与耗时，`BUFFERS` 显示缓存命中与磁盘读取块数：

```sql
EXPLAIN (ANALYZE, BUFFERS, TIMING OFF)
SELECT ...;
```

关注点：

- **Seq Scan / Index Scan / Bitmap Index Scan**：是否用上了预期索引；
- **estimated rows vs actual rows**：估算偏差过大常导致错误选择（如嵌套循环 vs Hash Join）；统计信息过旧时执行 `ANALYZE table`；
- **loops**：嵌套循环里子计划被重复执行的次数（BookHub 热榜查询会看到 `loops=5000`）；
- **Buffers: shared hit/read**：命中缓存与读磁盘的块数；
- **Execution Time**：实际耗时（关闭 TIMING 减少逐节点计时开销，数字更干净）。

### 25.3.2 热榜查询：相关子查询 + 组合索引

第 15、18 章的热榜查询按「近 30 天借阅次数、评分、ID」排序：

```sql
SELECT ... -- 图书视图字段
FROM books b ...
ORDER BY (
    SELECT count(*) FROM loans l
    WHERE l.book_id = b.id AND l.borrowed_at > now() - interval '30 days'
) DESC,
rating_avg DESC, b.id ASC
LIMIT $1;
```

在没有任何 `loans(book_id, borrowed_at)` 索引时，PostgreSQL 对每本书都要扫描 `loans` 全表统计 30 天内借阅数。我们用一个事务内的合成数据实验验证（实验脚本在事务中执行后 `ROLLBACK`，不污染数据库）：

- 数据规模：5,000 本图书、50,000 条借阅记录（分布在近 60 天内）；
- 查询：热榜排序 `LIMIT 10`。

| 阶段 | 执行时间 | 执行计划要点 |
|---|---:|---|
| 无组合索引 | **25,758 ms** | `Seq Scan on books`（5000 行），子计划对每本书 `Seq Scan on loans`（`loops=5000`） |
| 新增 `loans (book_id, borrowed_at DESC)` | **53.2 ms** | 子计划走 `Bitmap Index Scan on loans_book_borrowed_idx`，总共享命中约 15,687 块 |

提升约 **480 倍**。这直接支撑第 23 章「统计近 30 天借阅次数」与第 18 章热榜接口的响应时间。迁移文件 `0003_perf_indexes.sql` 中对应：

```sql
-- 1) 热榜查询：按 book_id 统计近 30 天借阅次数（每本书一个相关子查询）
CREATE INDEX IF NOT EXISTS loans_book_borrowed_idx ON loans (book_id, borrowed_at DESC);
```

设计原则：

- **等值列在前、范围/排序列在后**：`book_id = ? AND borrowed_at > ?`，组合索引 `(book_id, borrowed_at DESC)` 能同时完成等值定位与范围过滤；
- 若查询只要最近 30 天，可考虑部分索引 `WHERE borrowed_at > now() - interval '30 days'`——但 `now()` 不是 immutable，不能直接用；可以按年份分区或用定期维护的部分索引；
- 相关子查询仍有 `loops=5000` 次索引查找的固定开销；如果书籍数量增长到百万级，可改写为一次 `LEFT JOIN` 聚合子查询或物化热榜快照（配合第 23 章定时任务），这也是本章练习之一。

### 25.3.3 其他高频查询索引

`migrations/0003_perf_indexes.sql` 一并补齐了几类典型查询：

```sql
-- 2) 预约过期清理任务：只找 ready 且已过期的少量行
CREATE INDEX IF NOT EXISTS reservations_ready_expires_idx
    ON reservations (expires_at) WHERE status = 'ready';

-- 3) 审计日志按操作人 / 动作 / 资源类型筛选并按时间倒序分页
CREATE INDEX IF NOT EXISTS audit_logs_actor_idx ON audit_logs (actor_id, created_at DESC);
CREATE INDEX IF NOT EXISTS audit_logs_action_idx ON audit_logs (action, created_at DESC);
CREATE INDEX IF NOT EXISTS audit_logs_resource_type_idx
    ON audit_logs (resource_type, created_at DESC);
```

- **部分索引（Partial Index）**：预约表里绝大多数记录是历史 `expired/cancelled/fulfilled`，清理任务只关心 `status='ready'`；部分索引体积小、只索引活跃行，写入维护成本低；
- **筛选 + 排序组合**：审计日志列表 `WHERE actor_id = ? ORDER BY created_at DESC, id DESC LIMIT ...`，组合索引 `(actor_id, created_at DESC)` 避免「先过滤再排序」的 filesort；
- 注意 `audit_logs` 有几个可选筛选条件，组合索引并非万能；高选择性筛选（`actor_id`）走索引效果好，纯分页（无筛选）走已有的 `audit_logs_created_idx (created_at DESC)`。

### 25.3.4 模糊搜索与 `pg_trgm`

第 15 章图书列表的 `q` 参数使用 `ILIKE '%关键字%'` 同时匹配书名、作者名、ISBN：

```sql
WHERE (b.title ILIKE $1 OR a.name ILIKE $1 OR COALESCE(b.isbn, '') ILIKE $1)
```

以 `%` 开头的 `ILIKE` 无法使用普通 btree 索引（第 12 章的 `lower(title)` 索引同样无效），只能顺序扫描。解决方案是启用 PostgreSQL 的 `pg_trgm` 扩展，为文本建立三元组 GIN 索引：

```sql
-- 4) 书名 / 作者 / ISBN 模糊搜索（ILIKE '%关键字%'）：btree 无法命中，使用 pg_trgm GIN 索引
CREATE EXTENSION IF NOT EXISTS pg_trgm;
CREATE INDEX IF NOT EXISTS books_title_trgm_idx ON books USING GIN (title gin_trgm_ops);
CREATE INDEX IF NOT EXISTS books_isbn_trgm_idx ON books USING GIN (COALESCE(isbn, '') gin_trgm_ops);
CREATE INDEX IF NOT EXISTS authors_name_trgm_idx ON authors USING GIN (name gin_trgm_ops);
```

同样用合成数据实验（50,000 本图书，选择性关键词 `%Programming 4242%`）：

| 查询 | 无索引 | 有 trigram GIN 索引 |
|---|---:|---:|
| 单表书名筛选 `WHERE title ILIKE '%Programming 4242%'` | 91.5 ms（Seq Scan） | **7.3 ms**（Bitmap Index Scan on `books_title_trgm_idx`） |

但需要诚实指出一个实验发现：当查询是**跨表 JOIN + 三个字段 OR** 时，即使建了三个 GIN 索引，PostgreSQL 仍可能因为估算成本选择 Seq Scan（在 1.6ms~150ms 量级）。原因与对策：

1. `OR` 条件横跨 `books.title`、`authors.name`、`COALESCE(books.isbn,'')`，规划器难以用单一 bitmap OR 覆盖 JOIN 后的所有条件；
2. 数据量不够大时顺序扫描仍然很快，规划器不会强行用索引（`enable_seqscan` 强行关闭只适合诊断，不能用于生产）；
3. 真要让搜索可扩展，常见演进路线：
   - 将 `OR` 改写为 `UNION` 三个可独立走索引的子查询（配合 `LIMIT` 与去重）；
   - 使用 PostgreSQL 全文检索（`tsvector` + GIN + `ts_rank`）替代 `ILIKE`，支持分词、相关性排序；
   - 数据量/搜索需求很大时引入 OpenSearch / Meilisearch，通过 binlog/事件同步索引；
   - 至少给搜索接口加合理 `LIMIT` 与超时（BookHub 分页上限 50、全局 10s 超时已兜底）。

这体现了「索引不是银弹」：要结合**真实数据分布**看 `EXPLAIN ANALYZE`，用数据决定下一步。

### 25.3.5 索引设计原则与维护

- **按查询建索引，不要按列建索引**：先列出高频 SQL 的 WHERE / JOIN / ORDER BY 模式；
- **最左前缀**：组合索引 `(a, b, c)` 能服务 `a`、`a AND b`、`a AND b AND c`，不能跳过 `a` 直接服务 `b`；
- **写放大**：每个索引都会增加 INSERT/UPDATE 成本与磁盘占用。低选择性单列索引（如 `status`）通常收益很小；
- **关注使用统计**：

```sql
SELECT relname AS table, indexrelname AS index, idx_scan
FROM pg_stat_user_indexes
ORDER BY idx_scan ASC;
```

`idx_scan = 0` 的索引要评估是否删除；但注意统计信息在重启后清零，需要持续观察。

- **外键列**：PostgreSQL 不会自动为外键建索引；`ON DELETE` 检查与关联查询常需要为外键列建索引（BookHub 已有 `books.author_id`、`book_copies.book_id`、`loans(book_id, ...)` 等）；
- **定期 `ANALYZE`**：大表数据分布变化后更新统计信息（autovacuum 默认会做，批量导入后可手动 ANALYZE）。

### 25.3.6 深分页与查询改写

BookHub 列表接口使用 `LIMIT/OFFSET` 分页。`OFFSET 10000` 意味着数据库要扫描并丢弃前一万行，页码越深越慢。优化方向：

- 限制最大页码/最大偏移量（业务上通常只需要前几百页）；
- 改为**游标分页（Keyset Pagination）**：`WHERE (created_at, id) < ($last_created_at, $last_id) ORDER BY created_at DESC, id DESC LIMIT $n`，配合组合索引可以做到常数级定位；
- `COUNT(*)` 总数查询在大表上代价高，可缓存总数、估算值或只在第一页返回精确总数。

## 25.4 连接池与运行时调优

### 25.4.1 数据库连接池大小

BookHub 默认配置 `database.max_connections = 10`（每个应用实例最多 10 条连接）。估算原则：

```text
总连接数 = 实例数 × 每实例池大小
必须满足：总连接数 < PostgreSQL max_connections（默认 100，预留超级用户/运维连接）
```

经验公式（PostgreSQL 社区常见）：

```text
推荐连接数 ≈ (CPU 核心数 × 2) + 有效磁盘数
```

数据库连接不是越多越好：每条连接占用后端进程内存，过多并发会让 CPU 在上下文切换与锁等待间抖动。正确做法：

- 按数据库实际核数计算每实例池大小，例如 DB 4 核 → 每实例约 8~12 条；若部署 4 个应用实例，每实例 `max_connections = 8`，总计 32，给运维留足余量；
- 高并发场景引入 **PgBouncer**（事务级连接池）把大量应用连接复用到少量数据库连接；
- 观察连接等待：sqlx 池获取连接超时（默认 30s）与第 22 章 `/metrics` 中的请求延迟、错误率结合判断；
- 长事务（大扫描任务、慢查询）会占用连接不释放；后台任务（第 23 章）应分批提交，避免长事务锁住连接与行。

可以在 sqlx 池构造处进一步显式配置（当前默认值合适，生产可按需调整）：`max_connections`、`min_connections`、`acquire_timeout`、`idle_timeout`、`max_lifetime`（PostgreSQL 侧防火墙/负载均衡可能断开空闲连接，保证 `max_lifetime` 小于其超时）。当前 `src/db.rs` 已从配置读取 `max_connections`。

### 25.4.2 Redis 与 Tokio 运行时

- **Redis `ConnectionManager`**：内部自动重连、可廉价 `clone`，多请求共享同一连接管理器，命令通过多路复用发送；Redis 通常是微秒级内存操作，BookHub 用它做缓存、限流、幂等、刷新令牌，注意避免大 key 与 `KEYS *` 等 O(N) 阻塞命令（本项目只使用 `GET/SET/DEL/EVAL` 等）；
- **Tokio 工作线程数**：默认等于 CPU 逻辑核数，纯网络 I/O 的服务通常无需修改；可用 `TOKIO_WORKER_THREADS` 环境变量调整；
- **CPU 密集操作必须 `spawn_blocking`**：Argon2 密码哈希/校验（第 13 章）已经放进阻塞线程池，避免占用异步工作线程导致所有请求延迟抖动；
- **超时与背压**：全局 `TimeoutLayer` 10s、请求体限制 2MB（第 20 章）、`DefaultBodyLimit` 都是保护措施；慢 SQL 还可以在数据库侧设置 `statement_timeout` 作为兜底。

## 25.5 缓存与热点路径

第 18 章已经实现了 Redis 缓存体系，从性能视角复盘：

| 路径 | 优化手段 | 效果 | 代价 / 注意 |
|---|---|---|---|
| 图书详情 `GET /books/{id}` | Cache-aside + 负缓存 + TTL 抖动 + 回源互斥锁 | 热点图书详情命中时延迟从 DB 查询（~1ms）降至 Redis GET（~0.1ms），并避免缓存击穿 | 写路径必须失效；TTL 抖动防雪崩 |
| 热榜 `GET /books/hot` | 整段 JSON 缓存 300s±60s | 避免昂贵的 30 天借阅统计 SQL 被高频调用 | 热榜允许分钟级延迟；写路径不主动失效（靠 TTL） |
| 兜底 | 缓存故障 fail-open，回源数据库 / 限流放行 | Redis 不可用时服务不雪崩 | 需要监控 Redis 健康与降级日志 |

如何衡量缓存收益：

- 计算命中率：`keyspace_hits / (keyspace_hits + keyspace_misses)`（`redis-cli INFO stats`），或像第 22 章那样在应用侧增加命中/未命中计数器，接入 Grafana；
- 关注关键接口的 P95 延迟与数据库 QPS 变化：缓存生效后数据库读 QPS 应显著下降；
- 注意**缓存一致性**优先于极致命中率：写路径失效（第 18 章）保证用户写完立刻看到新数据。

## 25.6 负载测试：oha 与 k6

微基准验证单点函数，SQL 实验验证单条查询；要验证**整个服务在并发下的表现**，需要负载测试工具。

### 25.6.1 准备压测环境

1. **使用独立环境**：不要在共享开发库/生产库压测；至少单独启动 Docker Compose 的 PostgreSQL / Redis，并准备一批测试数据（数千图书、数千用户）；
2. **调高限流阈值**：BookHub 默认业务限流 120 次/分钟，压测时通过环境变量放宽（否则测到的都是 429）：

```bash
BOOKHUB__RATE_LIMIT__API_LIMIT=1000000 \
BOOKHUB__RATE_LIMIT__AUTH_LIMIT=1000000 \
cargo run --release -p bookhub
```

3. **启动观测栈**：确保第 22 章的 Prometheus / Grafana 可用，实时观察 RPS、P95/P99、错误率、CPU、数据库连接数；应用用 `--release` 运行，避免把调试构建的慢当作性能瓶颈。

### 25.6.2 oha

`oha` 是 Rust 编写的轻量 HTTP 压测工具（类似 oha / wrk / hey）：

```bash
cargo install oha --locked

# 场景 1：读多接口（健康检查与图书列表混合前先测单接口基线）
oha -z 30s -c 50 --no-tui http://127.0.0.1:3000/api/v1/books?page=1&page_size=20

# 场景 2：图书详情（缓存命中路径），替换为真实 book_id
oha -z 30s -c 100 --no-tui http://127.0.0.1:3000/api/v1/books/<BOOK_ID>

# 场景 3：突发压力测试（阶梯提高并发）
oha -z 30s -c 200 --no-tui http://127.0.0.1:3000/api/v1/books/hot
```

输出包含：成功/失败请求数、RPS、P50/P90/P95/P99 延迟、状态码分布、连接错误；将这些数字与 Grafana 曲线对照，判断瓶颈在应用、数据库还是 Redis。

### 25.6.3 k6（脚本化场景）

需要登录、下单/借书、限流验证等有状态流程时用 k6（JavaScript 脚本，Go 编写的压测引擎）：

```javascript
// loadtest/borrow.js
import http from 'k6/http';
import { check, sleep } from 'k6';
import { Trend } from 'k6/metrics';

const borrowLatency = new Trend('borrow_latency', true);

export const options = {
  stages: [
    { duration: '30s', target: 20 },   // 预热爬坡
    { duration: '2m', target: 20 },    // 基线负载
    { duration: '1m', target: 100 },   // 压力爬坡
    { duration: '30s', target: 0 },    // 收尾
  ],
  thresholds: {
    http_req_failed: ['rate<0.01'],          // 错误率 < 1%
    http_req_duration: ['p(95)<300'],        // P95 < 300ms
  },
};

const BASE = __ENV.BASE_URL || 'http://127.0.0.1:3000';

export default function () {
  const login = http.post(`${BASE}/api/v1/auth/login`, JSON.stringify({
    identifier: `bench_user_${__VU}`, password: 'password123',
  }), { headers: { 'Content-Type': 'application/json' } });
  const token = login.json('access_token');
  const params = { headers: { Authorization: `Bearer ${token}` } };

  const list = http.get(`${BASE}/api/v1/books?page=1&page_size=20`, params);
  check(list, { 'list 200': (r) => r.status === 200 });

  const borrow = http.post(`${BASE}/api/v1/loans`, JSON.stringify({ book_id: __ENV.BOOK_ID }), {
    headers: {
      'Content-Type': 'application/json',
      Authorization: `Bearer ${token}`,
      'Idempotency-Key': `bench-${__VU}-${__ITER}`,
    },
  });
  borrowLatency.add(borrow.timings.duration);
  check(borrow, {
    'borrow 201 or no copy': (r) => r.status === 201 || r.status === 409,
  });
  sleep(1);
}
```

```bash
k6 run -e BOOK_ID=<BOOK_ID> loadtest/borrow.js
```

> 压测脚本与数据准备属于演练资产，不随本书源码提交（不同环境 BASE_URL、用户与图书数据不同）；重点是理解场景设计。

### 25.6.4 压测方案与记录

推荐至少做四类测试：

| 类型 | 目的 | 方法 |
|---|---|---|
| 基线（Baseline） | 记录正常负载下的性能基线 | 固定 20~50 并发持续 2~5 分钟 |
| 爬坡/压力（Stress） | 找到吞吐拐点与瓶颈资源 | 逐步提高并发直到错误率上升或 P95 超标 |
| 尖峰（Spike） | 验证突发流量与恢复能力 | 短时间内并发骤增数倍再恢复 |
| 稳定性（Soak） | 发现内存泄漏、连接泄漏、缓存退化 | 中等负载持续数小时 |

记录模板：

| 场景 | 并发 | RPS | P50 | P95 | P99 | 错误率 | CPU | DB 连接 | 备注 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `GET /books` 基线 | 50 | 记录实测 | ... | ... | ... | ... | ... | ... | 命中缓存/未命中分开测 |
| `POST /loans` 压力 | 100 | ... | ... | ... | ... | 409 比例 | ... | ... | 副本数是上限，409 属正常业务拒绝 |

压测时注意区分**业务拒绝**与**系统错误**：并发借同一本书时大量 409 `NO_AVAILABLE_COPY` 是正确的并发控制结果，不应算作失败；但 5xx、连接超时、429（如果未放宽限流）才是需要关注的错误。

## 25.7 性能回归防护与进阶工具

- **基准回归**：把 `cargo bench -- --save-baseline main` 与 PR 分支对比；Criterion 报告会标出显著变化的基准；
- **火焰图**：排查 CPU 热点可用 `cargo flamegraph`（依赖 `perf`）或 `pprof`；能直观看到函数调用栈占比，比 micro-benchmark 更适合定位真实服务的热点；
- **异步运行时观测**：`tokio-console` 可观察任务调度延迟、阻塞任务、channel 堆积；
- **数据库观测**：启用 `pg_stat_statements` 扩展统计最耗时/最频繁 SQL；结合第 22 章的指标面板与慢查询日志；
- **Jemalloc / mimalloc**：高并发分配密集场景可尝试替换全局分配器，但应先有 profiling 证据；
- **编译优化**：PGO（Profile-Guided Optimization）可进一步提升 5%~10%，但构建流程复杂，通常放在核心服务后期优化阶段。

## C++ 开发者对照

| 主题 | C++ 常见做法 | Rust / BookHub 做法 |
|---|---|---|
| 微基准框架 | Google Benchmark `BENCHMARK(...)` + `DoNotOptimize` | Criterion `bench_function` + `std::hint::black_box`，HTML 报告与基线对比 |
| 性能剖析 | perf / gprof / Valgrind Callgrind / Intel VTune | `cargo flamegraph`、`pprof`，同类采样分析工具 |
| 数据库执行计划 | EXPLAIN ANALYZE + 索引优化 | 完全相同的 PostgreSQL 方法；本章合成数据实验可直接复用 |
| 模糊搜索索引 | 同样依赖 pg_trgm / Lucene / Elasticsearch | `pg_trgm` GIN 索引，规模更大时外置搜索引擎 |
| 连接池 | libpqxx / cpp-connector + 手写池或 PgBouncer | sqlx `PgPool` + `max_connections` 配置，可配 PgBouncer |
| 构建优化 | `-O3 -flto -march=native`、PGO | `lto = "thin"`、`codegen-units = 1`、`strip = true`，稳定工具链默认无 `-march=native`（可用 `target-cpu` 配置） |
| 压测工具 | wrk / ab / JMeter / Gatling | oha / k6，脚本化场景用 k6 |
| 内存分配 | tcmalloc / jemalloc 手动链接 | 可替换 `#[global_allocator]` 为 jemalloc/mimalloc；先测量再替换 |

心智转换：Rust 的零成本抽象与所有权模型消除了很多 C++ 中的隐式拷贝与内存管理风险，但**不会自动消除数据库查询、网络往返、锁竞争与缓存一致性问题**。绝大多数后端性能瓶颈在系统边界（SQL、序列化、网络、连接池），而不是语言本身；Rust 的优势在于：出现瓶颈时，你可以安全地重构为更高效的实现（并发、零拷贝、更紧凑的数据结构），而不引入内存安全隐患。

## 常见坑

1. **没有基准就「优化」**：把代码改得更「简洁」或「看起来更快」，可能因多一次内存分配/克隆而变慢。先测再改，改完用同一基准验证。
2. **忘记 `black_box`**：常数输入的纯函数可能被 LLVM 常量折叠，测出 0.1ns 的假成绩。对输入与结果使用 `std::hint::black_box`。
3. **微基准里做 I/O / 访问数据库**：噪声覆盖真实差异，还会受网络与容器调度影响；I/O 路径用压测与集成基准衡量。
4. **只看平均延迟**：平均值掩盖长尾；面向用户承诺应看 P95/P99，并与错误率、吞吐一起看。
5. **索引越多越好**：每个索引都增加写入与维护成本；定期用 `pg_stat_user_indexes` 清理 `idx_scan = 0` 的无用索引。
6. **以为 btree 能加速任意 `LIKE '%x%'`**：前缀通配符使 B-Tree 失效，需要 trigram GIN 或全文检索；且 `OR` 跨多表/表达式时规划器可能仍选顺序扫描，要看实际执行计划。
7. **组合索引列顺序随意**：`(book_id, borrowed_at)` 与 `(borrowed_at, book_id)` 服务的查询不同；等值列在前、范围/排序在后。
8. **`EXPLAIN` 没有 `ANALYZE` / 没有 `BUFFERS`**：只看估算成本容易被误导；要对照实际行数、循环次数与缓存命中。
9. **连接池开得过大**：多实例 × 大池瞬间打满 `max_connections`，出现 `too many clients already`；按数据库核数与实例数估算，必要时加 PgBouncer。
10. **在 debug 构建上做性能结论**：`cargo run` 默认 dev 配置，经过优化后可能差 5~50 倍；性能验证必须用 `--release` 或 bench profile。
11. **压测不真实**：只用 1 个用户 token 打同一个接口会命中单用户限流/同步锁；压测数据量太小导致热榜/分页全命中缓存或顺序扫描看起来很快；要模拟真实数据分布与多用户。
12. **混淆业务拒绝与系统错误**：并发借阅的 409 是预期并发控制结果；压测报告应单独统计各状态码分布，而不是只看「成功率」。
13. **深分页与超大事务**：`OFFSET` 很大、后台任务一次更新全表都是隐性性能地雷；用游标分页、分批提交。
14. **开启 LTO 后期望编译速度不变**：LTO 与单 codegen unit 会显著增加发布构建时间；开发与基准使用独立 profile 配置。
15. **Criterion 因 `cargo metadata` 卡死**：Criterion 0.8 默认通过调用 `cargo metadata` 定位 `target_directory`；某些环境（如父 `cargo bench` 持有目录锁、受限沙箱）下该子进程会等待锁而卡住。设置环境变量 `CARGO_TARGET_DIR`（或 `CRITERION_HOME`）即可跳过这一步。

## 小结与练习

本章完成了 BookHub 的性能优化闭环：

- 用 **Criterion** 为热路径纯函数建立可重复微基准，理解 `black_box`、统计区间、基线对比与 bench profile；
- 用 **`EXPLAIN (ANALYZE, BUFFERS)`** 与合成数据实验定位慢查询：
  - 热榜相关子查询新增 `loans(book_id, borrowed_at DESC)` 索引后从 **25.8 秒**降到 **53 毫秒**（约 480 倍）；
  - 书名选择性模糊查询在 `pg_trgm` GIN 索引下从 **91 毫秒**降到 **7.3 毫秒**，并诚实记录了跨表 OR 查询仍走顺序扫描的规划器行为；
- 新增部分索引、审计筛选组合索引，并理解索引设计原则、写放大与使用统计；
- 掌握连接池估算、Tokio 运行时与 CPU 密集任务处理、Redis 缓存收益评估；
- 建立 `oha` / `k6` 压测方案与记录模板，了解火焰图、`pg_stat_statements`、`tokio-console` 等进阶工具；
- 配置 Release 构建（thin LTO、单 codegen unit、strip）与 bench 构建权衡。

练习：

1. 在合成数据实验的基础上，把热榜查询改写为 `LEFT JOIN (SELECT book_id, count(*) ... WHERE borrowed_at > now() - interval '30 days' GROUP BY book_id)` 的形式，对比与原相关子查询的执行计划与耗时；再思考如果热榜还需要 `available_copies` 等实时字段，如何避免重复扫描。
2. 为 `GET /api/v1/books?q=...` 设计一个「可走索引」的改写方案：用 `UNION` 拆分三个字段查询并按相关度/ID 去重，或引入 `tsvector` 全文检索列与 GIN 索引，写迁移与基准对比。
3. 写一个 Criterion 参数化基准 `bench_with_input`，测试 `compute_fine` 在不同逾期天数（0、1、30、365）下的性能，并分析结果是否受分支预测影响。
4. 按 25.6 节搭建 oha / k6 压测环境，完成「图书列表基线」与「并发借阅压力」两组测试，填写结果记录表，并用 Grafana 截图/记录对应时间段的指标曲线，指出瓶颈资源。
5. 在 `config/default.toml` 中把 `database.max_connections` 从 10 调到 2 与 50 各跑一次基线压测，观察 P95 延迟、吞吐与错误率变化，验证连接池大小与并发度的关系。
6. 选一个你熟悉的业务查询，使用 `pg_stat_statements` 找出总耗时最高的 SQL，给出优化前后的 `EXPLAIN (ANALYZE, BUFFERS)` 对照。

下一章进入**安全加固**：按 OWASP API Security Top 10 逐项审计 BookHub，补齐安全响应头、CORS 收紧、密钥与依赖漏洞检查（cargo-audit / cargo-deny）、上传与输入边界防护、登录计时侧信道等内容。
