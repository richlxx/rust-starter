# 第 23 章 后台任务与定时作业

前 22 章里，BookHub 的所有行为几乎都由 HTTP 请求驱动：用户点一下借书，服务端就在请求生命周期内完成事务并返回。但真实系统里还有一类工作**没有对应的请求**，却必须准时发生：

- 借阅到期后，借阅记录应从 `active` 变为 `overdue`，并开始累计罚金——不能等用户下次访问才「懒计算」；
- 预约保留 3 天后用户仍未来取书，应立即释放名额并顺延给排队的下一位读者；
- 每天要有一份稳定的运营数据快照（借出、归还、逾期、预约、新增用户），供管理员看板与报表使用。

这些就是**后台任务（Background Jobs / Scheduled Tasks）**的用武之地。本章为 BookHub 增加三个后台任务与一个管理员运营总览接口，并重点解决分布式部署下的经典难题：

> 如果 BookHub 部署了 3 个实例，每个实例都启动定时循环，同一个任务会不会被重复执行 3 次？

## 本章目标

- 理解请求驱动与定时任务驱动的边界，知道哪些逻辑适合放进后台任务
- 掌握 **PostgreSQL 事务级咨询锁** `pg_try_advisory_xact_lock` 实现多实例防重入
- 实现**逾期扫描**任务：`active → overdue` 并计算应计罚金
- 实现**预约过期清理**任务：过期待取预约 + 队首等待者顺延，且遵守全局锁顺序
- 实现**每日统计聚合**任务：幂等 upsert 到 `daily_stats`，支持重复执行与补数
- 提供管理员接口 `GET /api/v1/admin/stats/overview`：实时计数 + 最近 7 天每日快照
- 用 `CancellationToken` + Tokio 任务实现**优雅停机**：收到 SIGTERM 时取消调度循环并等待退出
- 了解 `apalis`、`tokio-cron-scheduler`、K8s CronJob 等替代方案与选型思路

## 本章对应代码

| 文件 | 说明 |
|---|---|
| `bookhub/src/jobs/mod.rs` | 任务模块入口与 `try_lock` 咨询锁辅助函数 |
| `bookhub/src/jobs/overdue.rs` | 逾期扫描任务 |
| `bookhub/src/jobs/reservation_sweep.rs` | 预约过期清理与顺延任务 |
| `bookhub/src/jobs/stats.rs` | 每日统计聚合任务 |
| `bookhub/src/jobs/scheduler.rs` | 通用调度循环（interval + CancellationToken + 错误不退出） |
| `bookhub/src/modules/stats/{mod,model,dto,repo,service,handler,routes}.rs` | 运营统计模块与 `/admin/stats/overview` |
| `bookhub/src/routes.rs` | 挂载 stats 路由 |
| `bookhub/src/openapi.rs` | 注册新接口与 schema（28 路径 / 42 操作） |
| `bookhub/src/main.rs` | 启动调度器；优雅停机时取消任务并等待退出 |
| `bookhub/src/config.rs`、`config/default.toml` | `[jobs]` 配置段：开关与三个任务的定时间隔 |
| `bookhub/Cargo.toml`、`code/Cargo.toml` | 新增 `tokio-util`（`CancellationToken`） |
| `bookhub/tests/jobs.rs` | 四个集成测试：任务行为、幂等性、咨询锁、管理员接口权限 |
| `bookhub/tests/openapi.rs` | 更新路径 / 操作 / schema 断言 |

## 23.1 配置：让任务可开关、可调频率

`config/default.toml` 新增 `[jobs]`：

```toml
[jobs]
# 后台定时任务：逾期扫描、预约过期清理、每日统计聚合（多实例下用 PostgreSQL 咨询锁保证同一时刻只跑一份）
enabled = true
overdue_scan_interval_secs = 60
reservation_sweep_interval_secs = 60
stats_rollup_interval_secs = 300
```

对应强类型结构：

```rust
#[derive(Debug, Clone, Deserialize)]
pub struct JobsSection {
    pub enabled: bool,
    pub overdue_scan_interval_secs: u64,
    pub reservation_sweep_interval_secs: u64,
    pub stats_rollup_interval_secs: u64,
}
```

`validate()` 中校验三个间隔必须大于 0。设计要点：

- `enabled = false` 时调度器一个任务都不启动，方便测试环境、只跑 HTTP 的只读从库实例或手工排查；
- 间隔可配置，而不是写死常量：不同部署的容忍延迟不同（逾期 1 分钟内处理已足够）；
- 本地开发环境可以把间隔改成 5 秒观察日志；生产环境需要结合业务 SLA 与数据库负载调整。

## 23.2 多实例调度：PostgreSQL 事务级咨询锁

### 23.2.1 问题分析

先看几种常见方案：

| 方案 | 原理 | 优点 | 缺点 |
|---|---|---|---|
| 应用内定时器 | 每个实例各自 `tokio::time::interval` | 简单 | 多实例重复执行；任务逻辑必须幂等且避免重复通知/计费 |
| Redis `SET NX PX` | 抢分布式租约 | 快 | 需要处理租约续期、过期误判、Redis 不可用降级 |
| 数据库咨询锁（本书方案） | `pg_try_advisory_xact_lock(key)` | 与业务数据同一事务，天然原子；连接断开自动释放 | 锁绑定 PostgreSQL；极高频任务不适合 |
| 专用调度器（K8s CronJob / apalis / tokio-cron-scheduler） | 外部触发或带持久化队列 | 支持 cron 表达式、重试、优先级 | 引入额外组件/运维成本 |

BookHub 的任务只有 3 个、频率低（秒级到分钟级）、且业务数据本来就在 PostgreSQL 里。因此最合适的是：**每个实例都启动循环，但每个任务在事务内先尝试获取一把以任务命名的咨询锁，抢不到就跳过本次执行**。

`src/jobs/mod.rs` 中的辅助函数：

```rust
pub async fn try_lock(conn: &mut PgConnection, job: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("job:{job}"))
        .fetch_one(&mut *conn)
        .await
}
```

三个关键点：

1. **`pg_try_advisory_xact_lock` 是非阻塞的**：拿不到锁立刻返回 `false`，不会让其他实例的定时循环卡住等待；
2. **用 `hashtextextended($1, 0)` 把字符串键转成 64 位整数**：PostgreSQL 的咨询锁键是 integer 或 bigint，直接用任务名字符串不行；加上 `job:` 前缀避免与业务侧 `user:{id}`、`book:{id}` 的锁键混淆（第 16、17 章）；
3. **事务级锁（`_xact_`）而不是会话级锁**：锁在事务提交或回滚时自动释放。如果使用会话级 `pg_try_advisory_lock`，在连接池场景下连接归还池中并不会自动解锁，必须手工 `pg_advisory_unlock`，一旦代码路径提前 `return` 或 panic 就会永久持锁；事务级锁没有这个问题，进程崩溃、连接断开也会随事务结束释放。

### 23.2.2 为什么仍然要求任务幂等

锁解决的是「同一时刻不要并发跑两份」，但以下情况仍可能让任务执行多次：

- 拿锁后任务过程被中断，下一轮再次执行；
- 运维手工补跑某天统计；
- 锁过期或未来替换为其他调度方案。

所以每个任务本身的 SQL 都必须是**幂等**的：逾期扫描只更新 `status='active'` 的行、预约清理只处理 `status='ready' AND expires_at <= now()` 的行、统计聚合使用 `INSERT ... ON CONFLICT DO UPDATE`。锁 + 幂等是双保险。

## 23.3 逾期扫描任务

### 23.3.1 业务规则

- 只有 `status = 'active'` 且 `due_at < now()` 的借阅才变为 `overdue`；
- 变成 `overdue` 时写入当前应计罚金 `overdue_fine_cents`，按逾期天数向上取整（不足一天按一天）；
- 任务在 UTC 时间下运行，使用数据库 `now()` 作为时间基准，避免多实例时钟漂移。

`src/jobs/overdue.rs`：

```rust
pub async fn scan(state: &AppState) -> Result<Option<u64>, AppError> {
    scan_pool(&state.db, state.config.loan.daily_fine_cents).await
}

pub async fn scan_pool(pool: &PgPool, daily_fine_cents: i64) -> Result<Option<u64>, AppError> {
    let mut tx = pool.begin().await?;
    if !super::try_lock(&mut tx, "overdue_scan").await? {
        return Ok(None);
    }

    let result = sqlx::query(
        r#"
        UPDATE loans
        SET status = 'overdue',
            overdue_fine_cents = GREATEST(
                0,
                CEIL(EXTRACT(EPOCH FROM (now() - due_at)) / 86400.0)::BIGINT
            ) * $1,
            updated_at = now()
        WHERE status = 'active' AND due_at < now()
        "#,
    )
    .bind(daily_fine_cents)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(result.rows_affected()))
}
```

返回值 `Option<u64>` 的语义：

- `None`：本实例没抢到锁，说明其他实例正在执行，本次跳过；
- `Some(n)`：本次实际标记逾期的借阅数（`0` 也表示正常执行）。

罚金公式说明：

- `EXTRACT(EPOCH FROM (now() - due_at))` 得到逾期秒数（负数时 `GREATEST(0, ...)` 保护）；
- 除以 `86400.0` 后 `CEIL` 向上取整，不足一天按一天计；
- 乘以 `daily_fine_cents`（默认 100 分 / 天）；
- 这与应用侧 `loans::model::compute_fine` 的口径一致，归还时还会按实际归还时刻重新计算最终罚金并落库。

SQL 只筛选 `status = 'active'`，所以重复执行不会重复更新（第二次影响 0 行）；扫描范围走第 16 章已有的部分索引 `loans_open_due_idx ON loans (due_at) WHERE status IN ('active', 'overdue')`，数据量大时效率也有保障。如果未来表非常大，可以改为 `LIMIT 1000` 分批循环更新，避免单个事务锁行过多。

## 23.4 预约过期清理任务

第 17 章实现了预约队列：副本还回后，队首 `waiting` 会被提升为 `ready`，并设置 `expires_at = now() + reservation_hold_days`（默认 3 天）。但如果用户一直不来取书，需要有个任务在过期后：

1. 把 `ready` 预约置为 `expired`；
2. 释放出的可借名额**顺延**给下一位 `waiting` 用户（可能一次释放多个名额，要循环提升）。

`src/jobs/reservation_sweep.rs`：

```rust
pub async fn sweep(state: &AppState) -> Result<Option<SweepSummary>, AppError> {
    let hold_days = state.config.loan.reservation_hold_days;
    let mut tx = state.db.begin().await?;
    if !super::try_lock(&mut tx, "reservation_sweep").await? {
        return Ok(None);
    }

    // 先找出存在过期待取预约的图书（按 book_id 排序，保证多任务并发时锁顺序一致）
    let book_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT book_id FROM reservations \
         WHERE status = 'ready' AND expires_at IS NOT NULL AND expires_at <= now() \
         ORDER BY book_id",
    )
    .fetch_all(&mut *tx)
    .await?;

    let mut summary = SweepSummary::default();
    for book_id in book_ids {
        loans_repo::lock_book(&mut tx, book_id).await?;
        summary.expired += reservations_repo::expire_overdue_ready(&mut tx, book_id).await?;
        // 过期可能释放多个待取名额，循环提升直到没有可借副本或队列为空
        while reservations_service::promote_next_waiting(&mut tx, book_id, hold_days)
            .await?
            .is_some()
        {
            summary.promoted += 1;
        }
    }

    tx.commit().await?;
    Ok(Some(summary))
}
```

这里值得注意的并发细节：

- **复用既有业务函数**：`expire_overdue_ready`、`promote_next_waiting` 都是第 17 章实现的、持有图书级咨询锁前提下的函数，没有复制粘贴另一套逻辑；
- **遵守全局锁顺序**：第 16、17 章约定的锁顺序是 `book → reservation row`，本任务先获取任务级咨询锁，再按 `book_id` 升序逐个获取图书级咨询锁，最后更新预约行。按 `book_id` 排序避免两个事务以相反顺序锁多本书产生死锁；
- **事务粒度**：一次 sweep 处理所有含过期预约的图书放在同一事务中，保证要么全部顺延、要么全部回滚。如果过期预约涉及的图书特别多（例如大促后），可改为每本书一个小事务，减少单事务持锁时间；
- **不变量保持**：顺延后 `active_ready <= available_copies` 依然成立（由 `promote_next_waiting` 检查剩余可借副本数）。

`SweepSummary { expired, promoted }` 返回给调度器用于日志；返回 `None` 表示没抢到锁。

## 23.5 每日统计聚合任务

### 23.5.1 `daily_stats` 表与统计口径

第 12 章的迁移里已经有 `daily_stats` 表：

```sql
CREATE TABLE daily_stats (
    stat_date             DATE PRIMARY KEY,
    loans_created         INTEGER NOT NULL DEFAULT 0,
    loans_returned        INTEGER NOT NULL DEFAULT 0,
    loans_overdue         INTEGER NOT NULL DEFAULT 0,
    reservations_created  INTEGER NOT NULL DEFAULT 0,
    new_users             INTEGER NOT NULL DEFAULT 0,
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

本章统一采用 **UTC 自然日**口径（数据库时间与日志时间均为 UTC，避免服务器时区变化导致统计漂移）：

| 字段 | 口径 |
|---|---|
| `loans_created` | `borrowed_at` 落在该日的借阅数 |
| `loans_returned` | `status = 'returned'` 且 `returned_at` 落在该日的借阅数 |
| `loans_overdue` | `due_at` 落在该日且已逾期（当前 `overdue` 或逾期后归还）的借阅数 |
| `reservations_created` | `created_at` 落在该日的预约数（任意状态） |
| `new_users` | `created_at` 落在该日的注册用户数 |

### 23.5.2 幂等 upsert

`src/modules/stats/repo.rs` 中的 `upsert_day`：

```rust
pub async fn upsert_day(
    conn: &mut PgConnection,
    date: NaiveDate,
) -> Result<DailyStats, sqlx::Error> {
    sqlx::query_as::<_, DailyStats>(
        r#"
        INSERT INTO daily_stats (
            stat_date, loans_created, loans_returned, loans_overdue,
            reservations_created, new_users, updated_at
        )
        VALUES (
            $1,
            (SELECT COUNT(*)::int FROM loans WHERE (borrowed_at AT TIME ZONE 'UTC')::date = $1),
            (SELECT COUNT(*)::int FROM loans
              WHERE status = 'returned' AND returned_at IS NOT NULL
                AND (returned_at AT TIME ZONE 'UTC')::date = $1),
            (SELECT COUNT(*)::int FROM loans
              WHERE (due_at AT TIME ZONE 'UTC')::date = $1
                AND (status = 'overdue' OR (returned_at IS NOT NULL AND returned_at > due_at))),
            (SELECT COUNT(*)::int FROM reservations WHERE (created_at AT TIME ZONE 'UTC')::date = $1),
            (SELECT COUNT(*)::int FROM users WHERE (created_at AT TIME ZONE 'UTC')::date = $1),
            now()
        )
        ON CONFLICT (stat_date) DO UPDATE SET
            loans_created = EXCLUDED.loans_created,
            loans_returned = EXCLUDED.loans_returned,
            loans_overdue = EXCLUDED.loans_overdue,
            reservations_created = EXCLUDED.reservations_created,
            new_users = EXCLUDED.new_users,
            updated_at = now()
        RETURNING stat_date, loans_created, loans_returned, loans_overdue,
                  reservations_created, new_users, updated_at
        "#,
    )
    .bind(date)
    .fetch_one(&mut *conn)
    .await
}
```

设计说明：

- **`INSERT ... ON CONFLICT (stat_date) DO UPDATE`**：重复执行覆盖更新同一天记录，天然幂等。当天数据如果有延迟（例如昨天 23:59 的借阅在 00:01 才写完），下一次执行会修正；
- **`AT TIME ZONE 'UTC'`**：`TIMESTAMPTZ` 直接 `::date` 会使用数据库会话时区，显式转换到 UTC 保证跨环境一致；
- **`COUNT(*)::int`**：表字段是 `INTEGER`，而 PostgreSQL `COUNT(*)` 返回 `BIGINT`（`i64`），必须显式转型，否则 sqlx 会报类型不匹配（与第 16 章 `overdue_fine_cents` 的教训同类）；
- **不使用一条大 JOIN**：多个独立标量子查询各自走索引/顺序扫描，语义清晰、不会因 JOIN 产生重复计数。

任务包装 `src/jobs/stats.rs`：

```rust
pub async fn rollup_day(pool: &PgPool, date: NaiveDate) -> Result<Option<DailyStats>, AppError> {
    let mut tx = pool.begin().await?;
    if !super::try_lock(&mut tx, "stats_rollup").await? {
        return Ok(None);
    }
    let stats = repo::upsert_day(&mut tx, date).await?;
    tx.commit().await?;
    Ok(Some(stats))
}

pub async fn rollup_yesterday(state: &AppState) -> Result<Option<DailyStats>, AppError> {
    let yesterday = Utc::now().date_naive() - TimeDelta::days(1);
    rollup_day(&state.db, yesterday).await
}
```

调度器每 300 秒调用一次 `rollup_yesterday`；因为 upsert 幂等，即使一天内执行很多次也不会产生副作用（只是少量重复计算）。运维补数时可以直接调用 `rollup_day(pool, NaiveDate)` 重算任意历史日期——不需要单独写一个补数接口。

> 生产环境如果数据量很大，建议把统计任务改为每天凌晨低峰执行一次（例如 cron 表达式或 K8s CronJob），并配合第 22 章的 `stats_rollup` 日志与告警观察是否成功。

## 23.6 运营总览接口：`GET /api/v1/admin/stats/overview`

管理员需要同时看到两类数据：

1. **实时计数**：此刻系统里有多少用户、图书、副本、在借、逾期、预约；
2. **最近 7 天每日快照**：来自 `daily_stats` 的聚合数据，用于趋势判断。

### 23.6.1 响应结构

`src/modules/stats/dto.rs`：

```rust
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct StatsOverviewResponse {
    pub generated_at: DateTime<Utc>,
    pub realtime: RealtimeStats,
    pub daily: Vec<DailyStatsResponse>,
}

#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct RealtimeStats {
    pub total_users: i64,
    pub total_books: i64,
    pub total_copies: i64,
    pub available_copies: i64,
    pub open_loans: i64,
    pub overdue_loans: i64,
    pub open_reservations: i64,
    pub total_loans: i64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DailyStatsResponse {
    pub stat_date: NaiveDate,
    pub loans_created: i32,
    pub loans_returned: i32,
    pub loans_overdue: i32,
    pub reservations_created: i32,
    pub new_users: i32,
    pub updated_at: DateTime<Utc>,
}
```

响应示例：

```json
{
  "generated_at": "2026-12-31T12:00:00Z",
  "realtime": {
    "total_users": 128,
    "total_books": 342,
    "total_copies": 510,
    "available_copies": 421,
    "open_loans": 89,
    "overdue_loans": 3,
    "open_reservations": 12,
    "total_loans": 1560
  },
  "daily": [
    {
      "stat_date": "2026-12-30",
      "loans_created": 42,
      "loans_returned": 37,
      "loans_overdue": 2,
      "reservations_created": 8,
      "new_users": 5,
      "updated_at": "2026-12-31T12:00:00Z"
    }
  ]
}
```

### 23.6.2 实时计数 SQL

```rust
pub async fn realtime(pool: &PgPool) -> Result<RealtimeStats, sqlx::Error> {
    sqlx::query_as::<_, RealtimeStats>(
        r#"
        SELECT
            (SELECT COUNT(*) FROM users) AS total_users,
            (SELECT COUNT(*) FROM books) AS total_books,
            (SELECT COUNT(*) FROM book_copies) AS total_copies,
            (SELECT COUNT(*) FROM book_copies WHERE status = 'available') AS available_copies,
            (SELECT COUNT(*) FROM loans WHERE status IN ('active', 'overdue')) AS open_loans,
            (SELECT COUNT(*) FROM loans WHERE status = 'overdue') AS overdue_loans,
            (SELECT COUNT(*) FROM reservations WHERE status IN ('waiting', 'ready')) AS open_reservations,
            (SELECT COUNT(*) FROM loans) AS total_loans
        "#,
    )
    .fetch_one(pool)
    .await
}
```

- **一次往返**拿到所有计数，而不是 8 次 SQL 查询；
- 所有子查询都是 `COUNT(*)`，数据量很大时可以增加缓存（Redis 短 TTL）或改读 `daily_stats` 快照；
- `open_loans` 同时统计 `active` 与 `overdue`（两者都是未归还），`overdue_loans` 是其中已逾期的子集。

### 23.6.3 Handler、Service 与权限

与第 19 章审计日志接口完全一致，使用 `AdminUser` 提取器强制管理员权限：

```rust
#[utoipa::path(
    get,
    path = "/api/v1/admin/stats/overview",
    tag = "stats",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "运营总览（实时计数与最近 7 天每日聚合）", body = StatsOverviewResponse),
        (status = 403, description = "需要管理员权限", body = crate::error::ErrorResponse),
    )
)]
pub async fn overview(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<StatsOverviewResponse>, AppError> {
    Ok(Json(service::overview(&state).await?))
}
```

`service::overview` 调用 `repo::realtime` 与 `repo::list_recent(7)`；路由挂到 `business_routes` 后自动享受：

- JWT 认证与管理员鉴权；
- 业务限流、审计中间件（GET 不写审计）、指标中间件（第 22 章）；
- OpenAPI 文档（`/api/v1/admin/stats/overview` 已注册到 `ApiDoc`，路径数变为 28、操作数变为 42）。

## 23.7 调度循环与优雅停机

### 23.7.1 通用循环

`src/jobs/scheduler.rs` 用 `tokio::time::interval` 驱动每个任务，通过 `CancellationToken`（`tokio-util`）响应停机信号：

```rust
fn spawn_loop<F, Fut>(
    name: &'static str,
    period: Duration,
    cancel: CancellationToken,
    mut job: F,
) -> JoinHandle<()>
where
    F: FnMut() -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(period);
        // 某次执行超时（例如数据库抖动）时跳过错过的 tick，避免积压后连续突发补跑
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        tracing::info!(job = name, interval_secs = period.as_secs(), "后台任务循环已启动");
        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    tracing::info!(job = name, "后台任务收到取消信号，已停止");
                    break;
                }
                _ = ticker.tick() => {
                    job().await;
                }
            }
        }
    })
}
```

设计要点：

1. **`interval` 第一次 tick 立即完成**：应用启动后马上执行一次逾期扫描 / 预约清理 / 统计聚合，而不是等一个完整周期，避免启动后头一分钟的「盲区」；
2. **`MissedTickBehavior::Skip`**：默认行为是 `Burst`（如果任务执行时间超过间隔，会连续立即补跑多次）。对 BookHub 来说，某次数据库慢导致错过 tick 时，下个周期正常再跑即可，不需要补跑，Skip 更符合预期；
3. **任务失败不退出循环**：每个闭包里 `match` 任务结果，失败只记录 `tracing::error!`，调度循环继续；数据库临时抖动不会让后台任务永久死亡；
4. **`FnMut() -> Fut` 泛型辅助函数**：三个任务的闭包内部各自 `clone` 一份 `AppState` 构造 `async move` future，避免借用冲突，也让每个任务复用同一个循环框架；
5. **`CancellationToken` 比 `oneshot` 更适合多任务**：一个 token 可以 `clone` 给任意多个任务，`cancel.cancel()` 一次通知全部退出，并且 `cancelled()` 可以安全重复等待。

### 23.7.2 `main.rs` 中的启动与停机顺序

```rust
let state = AppState::new(config, pool, redis);
let listener = tokio::net::TcpListener::bind(&addr).await/* ... */;
tracing::info!(%addr, %env, "BookHub 已启动：http://{addr}/health/live");

// 后台定时任务：与 HTTP 服务共享同一个 AppState，通过 CancellationToken 优雅停止
let cancel = tokio_util::sync::CancellationToken::new();
let job_handles = bookhub::jobs::spawn_scheduler(state.clone(), cancel.clone());
let router = build_router(state);

axum::serve(listener, router)
    .with_graceful_shutdown(shutdown_signal())
    .await
    .expect("服务器异常退出");

cancel.cancel();
for handle in job_handles {
    let _ = handle.await;
}
tracing::info!("BookHub 已优雅退出");
telemetry_guard.shutdown().await;
```

完整的优雅关闭顺序：

1. 收到 SIGTERM / Ctrl+C，`axum::serve` 停止接受新连接，等待在途 HTTP 请求完成；
2. `cancel.cancel()` 通知所有后台任务循环退出；
3. 逐个 `await` 任务 JoinHandle，确保正在执行的事务提交或回滚完成，不丢任务、不留悬挂事务；
4. 冲刷 OpenTelemetry span，进程退出。

实际运行日志示例：

```text
INFO bookhub::jobs::scheduler: 后台任务循环已启动 job="overdue_scan" interval_secs=60
INFO bookhub::jobs::scheduler: 后台任务循环已启动 job="reservation_sweep" interval_secs=60
INFO bookhub::jobs::scheduler: 后台任务循环已启动 job="stats_rollup" interval_secs=300
INFO bookhub::jobs::scheduler: 每日统计聚合完成 job="stats_rollup" date=2026-12-30
INFO bookhub: 收到关闭信号，开始优雅关闭（等待进行中的请求完成）…
INFO bookhub::jobs::scheduler: 后台任务收到取消信号，已停止 job="overdue_scan"
INFO bookhub::jobs::scheduler: 后台任务收到取消信号，已停止 job="reservation_sweep"
INFO bookhub::jobs::scheduler: 后台任务收到取消信号，已停止 job="stats_rollup"
INFO bookhub: BookHub 已优雅退出
```

> 注意：如果某个任务在取消时正在执行一个很慢的查询，`handle.await` 会等待它完成。生产环境可在 `await` 外再包一层 `tokio::time::timeout`，超时后进程退出，依靠数据库连接断开回滚未提交事务。

## 23.8 测试：`tests/jobs.rs`

四个 `#[sqlx::test]` 集成测试覆盖任务行为与边界：

### 1. `overdue_scan_marks_overdue_and_respects_advisory_lock`

- 插入一条逾期 2 天 5 小时的 `active` 借阅与一条未到期借阅；
- 调用 `overdue::scan_pool(&pool, 100)` 返回 `Some(1)`；
- 断言逾期记录变为 `overdue` 且罚金为 `300`（向上取整 3 天 × 100 分），未到期记录保持 `active`；
- 再次调用返回 `Some(0)`，验证幂等；
- 另开事务用 `try_lock(&mut holder, "overdue_scan")` 占锁，再调用任务返回 `None`；释放锁后恢复执行并处理新逾期记录。

### 2. `reservation_sweep_expires_ready_and_promotes_waiter`

- 种子数据：图书 1 个可借副本；用户 A 的 `ready` 预约已过期 1 小时；用户 B 的 `waiting` 预约在前；
- 持锁时 `sweep` 返回 `None`；
- 正常执行返回 `SweepSummary { expired: 1, promoted: 1 }`；
- A 的预约变为 `expired`，B 的预约变为 `ready` 且 `expires_at` 约为 now + 3 天（测试容差 71~73 小时）；
- 再次执行返回 `{0, 0}`。

### 3. `stats_rollup_computes_daily_counts_idempotently_and_respects_lock`

- 固定 UTC 日期 `2026-01-15` 插入数据：
  - 当日注册 2 位用户；
  - 当日借出且当日归还 1 条；
  - 当日借出未归还 1 条；
  - 前一日借出、当日到期且已逾期 1 条（验证不计入 `loans_created`）；
  - 当日创建预约 1 条；
- 持锁时 `rollup_day` 返回 `None`；
- 正常执行后断言：`loans_created=2`、`loans_returned=1`、`loans_overdue=1`、`reservations_created=1`、`new_users=2`；
- 再插入一位当日注册用户后重跑：同一行被更新（`new_users=3`），`list_recent` 仍只有 1 行。

### 4. `admin_stats_overview_requires_admin_and_returns_realtime_and_daily`

- 通过 API 注册普通用户与管理员并提权，管理员创建图书与副本，普通用户借出；
- 调用 `rollup_day` 聚合今天；
- 权限断言：未登录 `401`、普通用户 `403`、管理员 `200`；
- 断言 `realtime` 各字段（`total_users=2`、`total_books=1`、`open_loans=1` 等）与 `daily[0]` 统计值正确。

这些测试同时覆盖了 SQL 口径、状态机、咨询锁与 HTTP 权限，运行需要 PostgreSQL（`cargo test -p bookhub --test jobs`）。

## 23.9 替代方案与演进方向

当前实现刻意保持「零新增中间件」，适合中小规模与让读者聚焦并发控制原理。随着任务增长，可以这样演进：

| 场景 | 推荐方案 | 说明 |
|---|---|---|
| 定时任务数量增多、需要 cron 表达式 | `tokio-cron-scheduler` | 进程内 cron 解析与调度，仍可配合 PG 咨询锁防重入 |
| 需要持久化队列、失败重试、并发度控制、任务状态查询 | `apalis` | 支持 Redis / PostgreSQL 作为后端，提供 Job 抽象、重试策略、中间件、优雅关停；将 `overdue::scan` 等封装为 `Job`，用 worker 消费 |
| 云原生环境 | Kubernetes CronJob + 单独二进制/子命令 | 如 `bookhub jobs rollup --date 2026-12-30`，CronJob 精确在每天 00:05 触发；与 HTTP 服务解耦 |
| 任务量非常大、需要分片/工作流 | 外置消息队列（Kafka / NATS）或 Temporal 类工作流引擎 | 任务状态与业务事件驱动结合 |

无论怎么演进，本章建立的原则不会变：

1. 任务 SQL **幂等**；
2. 明确**锁顺序**与事务边界；
3. 失败**记录日志与指标**，不要静默吞掉；
4. 进程**优雅停机**等待任务结束或超时退出。

## C++ 开发者对照

| 主题 | C++ 常见做法 | Rust / BookHub 做法 |
|---|---|---|
| 定时循环 | `std::thread` + `sleep_for` / `condition_variable::wait_for` | `tokio::spawn` + `tokio::time::interval`，多任务并发调度无需手写线程管理 |
| 取消与停机 | `std::atomic<bool> stop` / 自建信号量 | `tokio_util::sync::CancellationToken` + `tokio::select!`，语义清晰且可克隆广播 |
| 分布式互斥 | Redis `SETNX` 或数据库 `GET_LOCK` + RAII guard | `pg_try_advisory_xact_lock`，随事务自动释放，无需手写解锁 guard |
| 定时器漂移 | 手写计算下次唤醒时间 | `MissedTickBehavior::Skip` 处理错过的 tick |
| 统计聚合 | 手写事务 + `INSERT ... ON CONFLICT` | sqlx 参数绑定 + `ON CONFLICT DO UPDATE ... RETURNING`，类型由 `FromRow` 校验 |
| 周期任务发现 | 各自注册线程/定时器 | 一个 `spawn_scheduler` 集中装配，配置段统一开关与周期 |
| 闭包与未来 | lambda 捕获引用需注意生命周期 | `FnMut() -> Fut` + `clone` `Arc` 状态，编译器静态检查 `Send + 'static` 避免跨线程悬垂 |

心智转换：在 C++ 里后台任务通常意味着「自己管理线程生命周期、共享状态加锁、写 stop flag」；在 Rust/Tokio 里一个 `tokio::spawn` + `select!` + `CancellationToken` 就能表达同样的东西，且借用检查器会强制你在线程之间安全地共享状态（`AppState` 内部是 `Arc`、`PgPool`/`ConnectionManager` 都是 `Clone + Send + Sync`）。

## 常见坑

1. **在 HTTP 请求里顺手做定时任务**
   例如借书接口里顺便扫描一遍全表逾期——请求延迟不可控、并发时会重复执行、没有请求时就不执行。定时逻辑必须放到独立后台任务。

2. **多实例重复执行却没有锁**
   简单的 `tokio::spawn` 循环在每个 Pod 里都会跑；如果任务是「发通知」「扣款」这类非幂等操作，就会造成资损。至少要做到锁 + 幂等二者之一（最好两者都有）。

3. **用会话级 `pg_try_advisory_lock` 却忘了解锁**
   连接池会复用连接，锁会一直挂在池中某条连接上，其他实例永远抢不到，或者同一实例下次拿到不同连接又重复执行。任务级锁应使用事务级 `pg_try_advisory_xact_lock`，随事务提交/回滚自动释放。

4. **咨询锁键与业务锁冲突或未加前缀**
   咨询锁的键空间是整个数据库共享的。第 16、17 章用 `user:{id}`、`book:{id}`，本章用 `job:{name}`，避免键碰撞导致业务事务与后台任务互相阻塞。

5. **锁顺序不一致引发死锁**
   预约清理任务遍历多本书时，如果不按固定顺序加图书级咨询锁，可能与另一个同样按不同顺序遍历的事务形成循环等待。`ORDER BY book_id` 保证全局顺序一致。

6. **大批量更新放在一个长事务里**
   逾期扫描一次更新几十万行会长时间持锁、产生大量 WAL、阻塞其他事务。生产环境应分批（如每次 1000 行循环），或按时间范围分区处理。

7. **统计 SQL 类型不匹配或时区漂移**
   `COUNT(*)` 是 `BIGINT`（`i64`），写入 `INTEGER` 列必须 `::int`；`TIMESTAMPTZ::date` 依赖会话时区，应显式 `AT TIME ZONE 'UTC'`。测试中通过固定日期与明确的 UTC 时间戳验证口径。

8. **统计任务只在零点跑一次，失败后就永远缺一天**
   幂等 upsert + 周期重跑 / 补数函数（`rollup_day`）是更稳妥的策略；也可在调度器里同时重跑昨天与今天。

9. **后台任务错误导致循环静默退出**
   如果闭包里用 `?` 把错误传播到 `spawn_loop` 之外，Tokio 任务会结束且没人注意到。BookHub 在每个任务内部 `match` 并记录 `tracing::error!`，循环永不因单次失败退出。

10. **停机时直接退出进程**
    未提交的事务会被数据库回滚、正在处理的任务丢失、OTel span 未冲刷。正确顺序：先停 HTTP 接收 → 取消任务并 await → 冲刷遥测 → 退出。

11. **`interval` 默认 Burst 行为导致任务风暴**
    任务执行时间超过周期时，`tokio::time::interval` 默认会在下一次 `tick()` 连续立即返回多个 tick，瞬间补跑多次。使用 `MissedTickBehavior::Skip`。

## 小结与练习

本章为 BookHub 增加了完整的后台任务体系：

- 三个任务：**逾期扫描**（状态迁移 + 罚金）、**预约过期清理**（过期 + 顺延）、**每日统计聚合**（幂等 upsert）；
- 多实例安全：`pg_try_advisory_xact_lock` 任务级咨询锁 + SQL 幂等，抢不到锁返回 `None` 跳过；
- 管理员接口 `GET /api/v1/admin/stats/overview` 返回实时计数与最近 7 天快照，接入既有鉴权、限流、指标与 OpenAPI；
- `tokio::time::interval` + `CancellationToken` 的调度循环与完整优雅停机流程；
- 测试覆盖任务 SQL 口径、幂等、锁互斥与接口权限。

练习：

1. 给后台任务增加 Prometheus 指标：`bookhub_jobs_runs_total{job,outcome}`（outcome 可为 `success` / `skipped` / `error`）与 `bookhub_jobs_duration_seconds{job}` 直方图，复用第 22 章的 `metrics` 模块，并为每次任务执行计时。
2. 写一个管理员接口 `POST /api/v1/admin/stats/rollup?date=2026-12-30`，调用 `jobs::stats::rollup_day` 支持补数（注意校验日期格式与权限）。
3. 把逾期扫描改为分批更新（每批 500 行，循环直到影响 0 行），并思考如何保证多实例下分批循环过程中不重复处理同一行。
4. 将 `overdue::scan` 封装为一个 `apalis` 的 `Job`（可先阅读 apalis 文档），实现失败自动重试与任务状态查询，对比与当前内置调度器的优缺点。
5. 思考：如果 `daily_stats` 要支持按本地时区（如 `Asia/Shanghai`）出报表，SQL 中的日期表达式应如何修改？需要额外保存哪些信息？

下一章进入**测试体系**：测试分层（单元 / 集成 / 并发 / 契约）、`#[sqlx::test]` 隔离、测试辅助重构、`cargo-nextest` 与覆盖率工具，把 BookHub 现有的 60+ 个测试整理成可持续演进的质量保障体系。
