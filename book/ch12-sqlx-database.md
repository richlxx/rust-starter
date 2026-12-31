# 第 12 章 SQLx 与数据库基础

> **本章目标**
>
> - 用 Docker Compose 启动 PostgreSQL，并用 SQLx 迁移管理库表
> - 完成 BookHub 的库表设计：主键、约束、部分唯一索引与查询索引
> - 掌握 `PgPool` 连接池、`query`/`query_as`/`query_scalar` 与 `FromRow`
> - 理解事务、`#[sqlx::test]` 测试隔离，以及运行时查询与编译期检查的取舍
> - 落地数据库连接池与 `/health/ready` 就绪探针

本章对应代码：`code/bookhub/migrations/0001_init.sql`、`src/db.rs`、`src/routes.rs`（tag `ch12`）。

---

## 12.1 启动 PostgreSQL 与迁移

### Docker Compose

`code/bookhub/docker-compose.yml` 先加入数据库服务（后续章节会继续追加 Redis、Prometheus 等）：

```yaml
services:
  postgres:
    image: postgres:17-alpine
    environment:
      POSTGRES_USER: bookhub
      POSTGRES_PASSWORD: bookhub
      POSTGRES_DB: bookhub
    ports:
      - "5432:5432"
    volumes:
      - bookhub_pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U bookhub -d bookhub"]
      interval: 5s
      timeout: 3s
      retries: 10

volumes:
  bookhub_pgdata:
```

```bash
cd code/bookhub
docker compose up -d postgres
docker compose ps          # 等待 healthy
```

开发环境的连接串已经写在 `config/default.toml` 的 `[database]` 段。`sqlx::test` 宏还需要环境变量 `DATABASE_URL`（见 12.4），本地可以写进 `code/bookhub/.env`（仓库提供 `.env.example` 模板）：

```bash
cp .env.example .env
```

### 迁移文件

SQLx 的迁移就是按版本号顺序执行的 SQL 文件，放在 `migrations/` 目录：

```text
migrations/
├── 0001_init.sql          # 初始库表（本章）
└── 0002_xxx.sql           # 后续章节如有结构变更再追加
```

规则：

- 文件名 `<版本号>_<描述>.sql`，版本号单调递增；
- **已执行的迁移文件不可修改**（校验和会不匹配）；需要改结构就新增迁移；
- SQLx 用 `_sqlx_migrations` 表记录每个版本的执行状态，并在迁移期间加锁，避免多实例同时迁移冲突；
- 迁移可以通过 `sqlx::migrate!("./migrations")` 宏**编译期嵌入二进制**，部署时不需要携带 SQL 文件；也可以安装 `sqlx-cli` 用 `sqlx migrate run` 在 CI/CD 中单独执行。本书选择在程序内嵌迁移，启动时执行（第 22 章会讨论部署时的取舍）。

```rust
// src/db.rs
pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    sqlx::migrate!("./migrations").run(pool).await
}
```

---

## 12.2 BookHub 库表设计

`migrations/0001_init.sql` 一次性建好了全书需要的 10 张表。先看全景：

| 表 | 职责 | 关键约束 / 索引 |
|---|---|---|
| `users` | 用户与权限 | `username`/`email` 唯一；`role`、`status` 用 CHECK 限制取值 |
| `authors` / `categories` | 作者、分类 | 分类名唯一 |
| `books` | 图书元数据 | `isbn` 唯一；`author_id` 外键 RESTRICT；`rating_sum`/`rating_count` 冗余统计 |
| `book_copies` | **实体副本**（条码、状态） | 条码唯一；`(book_id, status)` 索引 |
| `loans` | 借阅记录 | 部分唯一索引保证**同一副本只有一条未归还借阅**；`(user_id, status)` 与到期时间部分索引 |
| `reservations` | 预约队列 | 部分唯一索引保证同一用户对同一本书只有一个进行中的预约；`(book_id, status, created_at)` 支持 FIFO 队列 |
| `reviews` | 评论评分 | `(book_id, user_id)` 唯一；`rating` CHECK 1..=5 |
| `audit_logs` | 管理员操作审计 | `created_at DESC` 索引 |
| `daily_stats` | 每日统计汇总 | `stat_date` 主键 |

### 几个值得说明的设计决策

**1. UUID v7 主键**

主键用应用侧生成的 UUID v7（`uuid::Uuid::now_v7()`）：时间有序（插入不会像随机 UUID v4 那样造成 B-tree 页分裂）、全局唯一（不暴露业务规模、方便 Tests/分库）、无需依赖数据库序列。代价是 16 字节索引比 bigint 大；对图书借阅这种规模完全可接受。

**2. 图书与实体副本分离**

`books` 是“书目信息”，`book_copies` 是每一本实体书。库存不是 `books` 上的一个数字，而是 `book_copies` 中 `status = 'available'` 的记录数。这样：

- 借阅直接引用具体的 `copy_id`，可以追踪哪一本被借走、哪一本丢失或维修；
- “并发抢最后一本”变成对 `book_copies` 行状态的条件更新（第 16 章），不需要维护锁或计数器；
- 预约队列只关心 `book_id`，不关心具体副本。

**3. 金额用整数“分”**

`overdue_fine_cents`、`daily_fine_cents` 都是整数分，避免浮点误差。展示时再除以 100 格式化为元。

**4. 时间统一 `TIMESTAMPTZ`**

不存本地时间字符串，不存 Unix 时间戳整数。SQLx 映射到 `chrono::DateTime<Utc>`。所有“现在”以数据库 `now()` 或应用 `Utc::now()` 为准，测试中可以做时间旅行（第 16 章会注入时钟或直接使用数据库时间）。

**5. 约束是最后一道防线**

应用层校验（validator）会给出友好的错误提示，但数据库约束保证即使有并发竞态、代码 bug 或手工改库，数据也不会进入非法状态：

- 部分唯一索引 `loans_copy_open_unique ON loans (copy_id) WHERE status IN ('active', 'overdue')`：任何并发路径下，一个副本都不可能同时有两条未归还借阅；
- 部分唯一索引 `reservations_user_book_open_unique`：同一用户对同一本书不能重复预约；
- CHECK 约束限制枚举字段取值与评分范围。

第 16 章的并发借阅会用这个索引作为最终保障，并在 service 层把唯一冲突（SQLSTATE `23505`）翻译成业务错误。

---

## 12.3 连接池：`PgPool`

```rust
// src/db.rs
pub fn connect(config: &DatabaseSection) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(config.max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect_lazy(&config.url)
}
```

- `PgPool` 内部是 `Arc`，克隆廉价，直接放进 `AppState` 共享。
- `max_connections`：连接池上限。经验值从“数据库 `max_connections` ÷ 实例数”开始，再按压测调整（第 25 章）。连接是宝贵资源，越大不一定越快。
- `acquire_timeout`：拿不到连接时的等待上限，超时返回错误而不是无限悬挂。**每个数据库操作都应有超时意识**（另有全局 10s 的 TimeoutLayer 兜底）。
- `connect_lazy`：只建池、不立刻连库（第一个查询才连）。本章在 `main` 里显式 `ping` 一次，让启动期就能暴露连接问题；持久化/后台任务等场景也可以直接 `connect`（立即建连）。
- 就绪探针复用 `ping`：

```rust
pub async fn ping(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(pool).await?;
    Ok(())
}
```

`/health/ready` 在 2 秒超时内执行 `ping`，成功 200，失败 503：

```rust
async fn ready(State(state): State<AppState>) -> (StatusCode, Json<serde_json::Value>) {
    let db_ok = tokio::time::timeout(Duration::from_secs(2), db::ping(&state.db)).await;
    match db_ok {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "status": "ok", "checks": { "database": "ok" } }))),
        _ => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "status": "unavailable", "checks": { "database": "error" } })),
        ),
    }
}
```

**liveness 与 readiness 的区别**：`/health/live` 只表示进程活着（不查依赖），失败时编排平台会重启容器；`/health/ready` 表示“现在能处理业务请求”，数据库挂了返回 503 让负载均衡暂时摘掉这个实例，但容器不重启。第 22 章会把两者接到 Kubernetes/Docker 的探针配置。

---

## 12.4 SQLx 基本用法

### 查询函数

```rust
// 标量查询：返回单列
let count: i64 = sqlx::query_scalar("SELECT count(*) FROM books").fetch_one(&pool).await?;

// 行查询：手动按列取值
let row = sqlx::query("SELECT id, title FROM books WHERE id = $1")
    .bind(book_id)
    .fetch_optional(&pool)
    .await?;
if let Some(row) = row {
    let id: Uuid = row.get("id");
    let title: String = row.get("title");
}

// 映射到结构体：FromRow
#[derive(Debug, sqlx::FromRow)]
pub struct BookRow {
    pub id: Uuid,
    pub title: String,
    pub rating_sum: i32,
    pub rating_count: i32,
}

let books: Vec<BookRow> = sqlx::query_as::<_, BookRow>(
    "SELECT id, title, rating_sum, rating_count FROM books ORDER BY created_at DESC LIMIT $1",
)
.bind(20_i64)
.fetch_all(&pool)
.await?;
```

- 占位符用 `$1`、`$2`（PostgreSQL 风格），`bind` 按顺序绑定，**永远不要拼接 SQL 字符串**（注入风险）；
- `fetch_one`（必须有一行）、`fetch_optional`（0 或 1 行，返回 `Option`）、`fetch_all`（0 或多行，返回 `Vec`）、`execute`（写操作，返回影响行数）；
- 列类型不匹配会在运行时返回 `sqlx::Error::ColumnDecode`；用 `FromRow` 时列名要与结构体字段一致（或用 `#[sqlx(rename = "...")]`）。

### 运行时查询 vs 编译期检查

SQLx 有两种查询风格：

| 风格 | 写法 | 检查时机 | 代价 |
|---|---|---|---|
| 运行时 | `sqlx::query` / `query_as` / `query_scalar` | 运行时（错误变成 `sqlx::Error`） | 编译不需要数据库 |
| 编译期 | `sqlx::query!` / `query_as!` 宏 | 编译期连接数据库检查 SQL、类型、列名 | 编译环境需要 `DATABASE_URL`，或用 `cargo sqlx prepare` 生成离线缓存 `.sqlx/` |

本书的 BookHub **统一使用运行时查询 + `FromRow`**：读者克隆仓库后无需先起数据库、安装 `sqlx-cli` 就能 `cargo build/test`，对教学项目更友好。生产项目可以升级到 `query!` 宏（有 CI 的 `DATABASE_URL` 和 `.sqlx` 缓存时非常顺滑），它能提前发现列名拼错、类型不匹配等问题；两种风格在同一个项目里可以混用。

> **提示**：运行时风格也并不“瞎”——第 24 章的集成测试会覆盖每条 SQL 路径，SQL 写错会在测试中暴露；`FromRow` 字段类型不匹配也一样。

### 测试隔离：`#[sqlx::test]`

```rust
#[sqlx::test]
async fn migrations_create_expected_tables(pool: PgPool) {
    // 每个测试拿到独立的新数据库，自动执行 migrations 目录下的迁移
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables \
         WHERE table_schema = 'public' ORDER BY table_name",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(tables.contains(&"loans".to_string()));
}

#[sqlx::test]
async fn schema_enforces_unique_username(pool: PgPool) {
    // 插入两次同名用户，断言 SQLSTATE 23505（unique_violation）
    // ...
}
```

- `#[sqlx::test]` 读取环境变量 `DATABASE_URL`，为每个测试创建临时数据库、执行迁移、注入 `PgPool`，测试结束自动删除数据库；
- 数据互不干扰，多个测试可并行执行；
- 运行前需要导出 `DATABASE_URL=postgres://bookhub:bookhub@localhost:5432/bookhub`（连接用户需要有 `CREATEDB` 权限；compose 里的 `bookhub` 是超级用户，没问题）。

`tests/db.rs` 还验证了两个关键约束：用户名唯一冲突返回 `23505`；同一副本插入第二条未归还借阅被部分唯一索引拦截。第 16 章的并发借阅测试会进一步验证这个索引在真实并发下的表现。

---

## 12.5 类型映射速查

| PostgreSQL | Rust | 备注 |
|---|---|---|
| `UUID` | `uuid::Uuid` | 需要 sqlx 的 `uuid` feature |
| `TIMESTAMPTZ` | `chrono::DateTime<Utc>` | 需要 `chrono` feature |
| `DATE` | `chrono::NaiveDate` | `daily_stats.stat_date` |
| `TEXT` / `VARCHAR` | `String` | `NOT NULL` 用 `String`，可空用 `Option<String>` |
| `SMALLINT` / `INTEGER` | `i16` / `i32` | 计数可用 `i64`（PostgreSQL 无 `BIGINT` 映射问题） |
| `BIGINT` | `i64` | |
| `BOOLEAN` | `bool` | |
| `JSONB` | `serde_json::Value` | 需要 `json` feature |
| `NUMERIC` | `rust_decimal::Decimal` 或 cast 成 `f64` | 本书金额用整数，不涉及 |
| `T[]` 数组 | `Vec<T>` | 需要 `postgres` feature 自带的数组支持 |

一个常见陷阱：`Option<T>` 只用于**可空列**。如果列是 `NOT NULL` 而结构体字段写成 `Option<T>`，SQLx 运行时会报类型不匹配；反之可空列用非 `Option` 会在遇到 NULL 时解码失败。

---

## 12.6 事务预览

事务是下一阶段的核心（借阅、归还、评分聚合都依赖它），先看 API 形状：

```rust
let mut tx = pool.begin().await?;

sqlx::query("UPDATE book_copies SET status = 'borrowed' WHERE id = $1 AND status = 'available'")
    .bind(copy_id)
    .execute(&mut *tx)
    .await?;

sqlx::query("INSERT INTO loans (...) VALUES (...)")
    .bind(loan_id)
    // ...
    .execute(&mut *tx)
    .await?;

tx.commit().await?;   // 不调用 commit 就 drop，会自动 rollback
```

要点：

- `pool.begin()` 从连接池取出一个连接并开启事务，返回 `Transaction`；
- 事务内执行语句用 `&mut *tx`（它实现了 `Executor`）；
- 作用域结束前不 `commit` 就 `drop`，SQLx 会自动回滚——依赖 RAII 保证“忘提交不会留下半截写入”；
- 事务内要避免长时间等待外部 IO（如调用第三方 API），会占着连接阻塞其他请求。

第 16 章会用“条件更新 + 事务”解决并发借阅，并讨论 `SELECT ... FOR UPDATE`、行锁与重试。

---

## 12.7 动态查询与分页预告

图书搜索需要“关键字可选、分类可选、排序字段可变、分页”，静态 SQL 拼不出来，SQLx 提供 `QueryBuilder`：

```rust
use sqlx::QueryBuilder;

let mut qb: QueryBuilder<sqlx::Postgres> = QueryBuilder::new(
    "SELECT b.id, b.title, a.name AS author_name \
     FROM books b JOIN authors a ON a.id = b.author_id WHERE 1 = 1",
);
if let Some(keyword) = &keyword {
    qb.push(" AND (b.title ILIKE ").push_bind(format!("%{keyword}%"))
      .push(" OR a.name ILIKE ").push_bind(format!("%{keyword}%")).push(")");
}
if let Some(category_id) = category_id {
    qb.push(" AND b.category_id = ").push_bind(category_id);
}
// 排序字段用白名单枚举映射到固定 SQL 片段，不能把用户输入直接拼进去
qb.push(" ORDER BY b.created_at DESC LIMIT ").push_bind(limit).push(" OFFSET ").push_bind(offset);

let rows: Vec<BookListRow> = qb.build_query_as().fetch_all(&pool).await?;
```

- `push_bind` 始终参数化，**用户输入永远不要用 `push` 拼进 SQL**；排序方向、表名这类无法参数化的部分用枚举白名单映射。
- 分页通常同时需要总数：`total = SELECT count(*) ...` 复用同样的过滤条件（第 15 章会把过滤条件封装成可复用的 `BookFilter`）。
- 深分页（`OFFSET` 很大）随页数变慢，大数据量场景用 keyset 分页（按 `(created_at, id)` 游标）；本书规模下 `OFFSET` 足够，第 25 章会讨论。

第 15 章实现图书列表时会真正写完整版本。

---

## 12.8 BookHub 落地：数据库接入

本章对 BookHub 的改动：

| 文件 | 内容 |
|---|---|
| `docker-compose.yml` | PostgreSQL 17 服务（健康检查 + 数据卷） |
| `.env.example` | `DATABASE_URL` 等本地环境变量模板 |
| `migrations/0001_init.sql` | 10 张表 + 约束 + 索引 |
| `src/db.rs` | `connect` / `ping` / `migrate` |
| `src/state.rs` | `AppState` 增加 `pub db: PgPool` |
| `src/routes.rs` | 新增 `/health/ready`（数据库连通性检查） |
| `src/main.rs` | 启动时 `connect → ping → migrate`，失败即退出 |
| `tests/db.rs` | 迁移建表、唯一约束、部分唯一索引 |
| `tests/health.rs` | ready 探针的 200 与 503 两种情况 |
| `tests/common/mod.rs` | `test_state()`（惰性池）与 `test_state_with(pool)`（sqlx::test 注入） |

启动验证：

```bash
cd code/bookhub
docker compose up -d postgres
cp .env.example .env
cd .. && cargo run -p bookhub
# 另开终端
curl -i http://127.0.0.1:3000/health/ready
```

运行测试：

```bash
export DATABASE_URL=postgres://bookhub:bookhub@localhost:5432/bookhub
cargo test -p bookhub
```

---

## 12.9 常见坑

1. **用 `f64` 存金额**：`0.1 + 0.2 != 0.3`。金额统一整数分。
2. **用 `TIMESTAMP`（无时区）而不是 `TIMESTAMPTZ`**：跨时区与夏令时会出错。
3. **依赖应用层保证唯一性**：并发下“先查再插”一定会有漏网之鱼。唯一索引/部分唯一索引 + 捕获 `23505` 才可靠。
4. **修改已执行的迁移文件**：会触发 checksum mismatch。改结构新增迁移。
5. **连接池设得过大**：每个连接占数据库内存与进程；按数据库承载能力与实例数计算，再压测调整。
6. **迁移与启动强耦合**：启动即迁移方便开发，但多个版本同时在滚动发布时可能出现旧代码遇到新结构的问题。生产发布流程应把迁移作为独立步骤并在发布说明中强调向后兼容（第 22 章）。
7. **忘了连接池获取超时/查询超时**：慢查询会把连接池耗尽，整个服务被拖死。`acquire_timeout` + `statement_timeout`（数据库或连接参数）双保险。
8. **就绪探针里执行重查询**：探针会被高频调用，用 `SELECT 1` 或 `pool.acquire()` 即可，且必须短超时。

---

## 12.10 小结与练习

**小结**

- 迁移文件在 `migrations/`，SQLx 用 `_sqlx_migrations` 记录版本；`sqlx::migrate!()` 可把迁移嵌入二进制。
- BookHub 10 张表：UUID v7 主键、TIMESTAMPTZ、金额整数分、图书与副本分离、部分唯一索引守住并发约束。
- `PgPool` 克隆廉价，放进 `AppState`；`acquire_timeout` 防止无限等待；`/health/ready` 用 `SELECT 1` + 短超时。
- 运行时查询（`query`/`query_as`/`FromRow`）便于免数据库编译；`query!` 宏提供编译期检查。
- `#[sqlx::test]` 为每个测试创建独立数据库并自动迁移。
- 事务 `pool.begin()` + `&mut *tx` + `commit()`，未提交 drop 自动回滚。

**练习**

1. 写一个 `#[sqlx::test]`，验证 `reviews.rating` 的 CHECK 约束：插入 `rating = 6` 应失败（SQLSTATE `23514`）。
2. 写一个 `#[sqlx::test]`，验证删除有借阅记录的副本（或用户）会被外键 RESTRICT 拦截（SQLSTATE `23503`）。
3. 在 `db.rs` 中增加 `pub async fn server_time(pool: &PgPool) -> Result<DateTime<Utc>, sqlx::Error>`，返回数据库 `now()`；思考为什么某些业务时间应使用数据库时间而不是应用服务器时间。

下一章开始写第一个完整业务模块：用户注册与登录。
