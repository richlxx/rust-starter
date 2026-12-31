# 附录 H SQLx 与 ORM 选型对比（SeaORM / Diesel）

> 本附录回答一个高频问题：**BookHub 用了 SQLx，有没有必要换成 ORM？** 先给结论：不是必须，而且对本书这个项目而言，保留 SQLx 更合适；但真实团队里 SQLx、SeaORM、Diesel 各有适用场景，下面给出可操作的对比与迁移建议。

## H.1 先厘清概念：SQLx 不是 ORM

- **SQLx** 是异步 SQL 工具包：连接池、参数绑定、查询执行、事务、迁移、`FromRow` 映射。它**不**管理实体关系，也不替你生成 SQL 或跟踪脏数据——你写的 SQL 就是实际执行的 SQL。
- **ORM**（对象关系映射）把表映射为实体对象，提供关系导航、查询构造器、迁移、变更跟踪等。Rust 生态里最主流的两类代表是：
  - **SeaORM**：基于 SQLx 的异步 ORM，实体 + `ActiveModel` + 查询构造器（底层 `sea-query`），适合偏好异步与活跃记录风格的团队；
  - **Diesel**：同步、强类型查询 DSL + schema 宏，编译期校验 SQL 与类型；异步通常搭配 `diesel-async`。

BookHub 用 SQLx 不是「简化版 ORM」，而是一种主动取舍：把 SQL 当一等公民，换取并发控制与性能优化上的完全掌控。

## H.2 三种方案核心对比

| 维度 | SQLx | SeaORM | Diesel（+ diesel-async） |
|---|---|---|---|
| 定位 | 异步 SQL 工具包 | 基于 SQLx 的异步 ORM | 编译期类型安全查询 DSL / ORM |
| 编程模型 | 直接写 SQL + `FromRow` | 实体 `find`/`filter`/`ActiveModel` | 表结构宏 + 查询 DSL，`Queryable`/`Insertable` |
| 异步支持 | 原生 Tokio | 原生异步（沿用 SQLx 驱动） | 同步为主；异步需 `diesel-async` + 连接池 |
| 类型安全 | 运行时 decode；宏可编译期检查（需 DB/离线缓存） | 构造器类型检查；复杂表达式更宽松 | 编译期最强，schema 与 Rust 类型强绑定 |
| 复杂 SQL 表达力 | 完全自由（CTE、窗口函数、`FOR UPDATE SKIP LOCKED`、部分索引条件） | 常用查询顺手；复杂 SQL 需 `sea-query` 高级 API 或原生 `Statement` | 普通查询优雅；动态/超复杂 SQL 较费劲 |
| 动态查询（可选过滤条件） | 用 `QueryBuilder` 或拼条件绑定 | `Condition`/`if let Some` 组合较自然 | 需要 `BoxedSelectStatement` 等额外技巧 |
| 关系/关联加载 | 手动 JOIN / 子查询，或分两次查 | 支持关系定义、`find_with_related`、懒加载（注意 N+1） | `belonging_to`/`grouped_by` 等，同样注意 N+1 |
| 迁移 | `migrations/` + `sqlx::migrate!`，SQL 文件 | `sea-orm-cli` 生成/执行迁移，Rust 迁移或 SQL | `diesel migration`，SQL/DSL 混合 |
| 测试配合 | `#[sqlx::test]` 天然适配（按文件迁移建临时库） | 可用 SQLx 测试池执行迁移，但需统一迁移来源 | 需自行建测试库、运行 diesel migrations |
| 样板代码 | 中等（DTO/`FromRow`/手写 SQL） | 少（CRUD 快），但实体/关系配置多 | 中（schema 自动生成，查询 DSL 简洁） |
| 编译时间/心智负担 | 轻，报错直观 | 中等，trait/生命周期错误偶有复杂 | 较重，宏展开与类型错误信息较长 |
| 学习曲线 | 会 SQL 即可上手 | 需理解 Entity/ActiveModel/Relation/Transaction | 需理解 DSL、生命周期、`Optional`/`Nullable` 等 |
| 对 BookHub 的适配 | 高：事务、咨询锁、部分唯一索引、热榜/统计 SQL、EXPLAIN 调优都直接可控 | 中：CRUD 模块舒服，借阅/预约锁逻辑仍需退回原生 SQL | 中低：异步栈需额外组合，动态列表查询较繁琐 |
| 适用团队 | 重视 SQL 可控性、性能与透明行为 | 偏好异步 + ORM 开发效率、CRUD 占多数的业务后台 | 偏好强静态类型、同步代码或已有 Diesel 经验 |

> 版本说明：Rust ORM 生态版本迭代快，上表按本书写作时的主流版本（SQLx 0.9、SeaORM 1.x、Diesel 2.x）归纳，具体 API 以各自文档为准。

## H.3 同一查询的三种写法（示意）

需求：分页查询图书列表，支持可选关键字、作者过滤，返回作者名、分类名与可借副本数。

### SQLx（BookHub 当前写法，节选）

```rust
let rows: Vec<BookRow> = sqlx::query_as(
    r#"
    SELECT b.id, b.title, a.name AS author_name, c.name AS category_name,
           (SELECT COUNT(*) FROM book_copies bc
             WHERE bc.book_id = b.id AND bc.status = 'available') AS available_copies
    FROM books b
    JOIN authors a ON a.id = b.author_id
    LEFT JOIN categories c ON c.id = b.category_id
    WHERE ($1::text IS NULL OR b.title ILIKE '%' || $1 || '%')
      AND ($2::uuid IS NULL OR b.author_id = $2)
    ORDER BY b.created_at DESC
    LIMIT $3 OFFSET $4
    "#,
)
.bind(keyword)
.bind(author_id)
.bind(page_size)
.bind(offset)
.fetch_all(&pool)
.await?;
```

特点：SQL 可读、可直接拿去 `EXPLAIN (ANALYZE, BUFFERS)`；部分索引、`SKIP LOCKED`、咨询锁等都能原样表达；参数绑定防注入；代价是要自己写 SQL 与 `FromRow`。

### SeaORM（示意）

```rust
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder};

let query = Book::find()
    .find_also_related(Author)
    .find_also_related(Category)
    .filter(
        Condition::all()
            .add_option(keyword.map(|k| Column::Title.contains(k)))
            .add_option(author_id.map(|id| Column::AuthorId.eq(id))),
    )
    .order_by_desc(Column::CreatedAt)
    .paginate(db, page_size);

let page = query.fetch_page(page - 1).await?;
```

特点：CRUD 与条件组合简洁；但「可借副本数」这类计算列、以及借阅事务里的 `FOR UPDATE SKIP LOCKED`、预约不变量维护，通常仍要落到 `Statement::from_sql_and_values` 原生 SQL。

### Diesel（示意）

```rust
use diesel::prelude::*;
use diesel_async::RunQueryDsl;

let books = books::table
    .inner_join(authors::table.on(authors::id.eq(books::author_id)))
    .left_join(categories::table.on(categories::id.nullable().eq(books::category_id)))
    .filter(keyword.map(|k| books::title.ilike(format!("%{k}%"))).into_boxed())
    .order(books::created_at.desc())
    .limit(page_size)
    .offset(offset)
    .select((books::id, books::title, authors::name.nullable(), categories::name.nullable()))
    .load::<BookListRow>(&mut conn)
    .await?;
```

特点：类型安全与 schema 校验最好，写错列名/类型在编译期就会报错；但子查询、条件列和锁子句需要更多 DSL 技巧，异步还需 `diesel-async` 与连接池配套。

## H.4 什么情况下值得换 ORM？

满足以下多数条件时，引入 SeaORM/Diesel 收益较大：

1. **业务以 CRUD 为主**：大量「按 id 增删改查 + 简单过滤」，复杂 SQL 和并发锁逻辑占比低；
2. **实体关系多、需要频繁装载关联**：`book -> reviews -> user` 之类的数据导航，手工 JOIN 重复度高；
3. **团队更熟悉 ORM**：成员来自 Hibernate/MyBatis/ActiveRecord 背景，统一 ORM 降低沟通成本；
4. **希望减少手写映射样板**：实体与 schema 同步生成，修改字段后编译器能指出未同步处；
5. **能接受额外约束**：统一迁移工具、注意懒加载 N+1、对复杂 SQL 保留原生出口、接受更长编译时间。

以下情况建议**保留 SQLx**（或 ORM 仅用于简单 CRUD 模块）：

- 核心价值在复杂查询、报表统计、事务并发控制（锁顺序、咨询锁、`SKIP LOCKED`、部分唯一索引）；
- 性能敏感，需要直接用 `EXPLAIN` 验证索引命中与 SQL 形状；
- 需要使用 PostgreSQL 专有特性（`ON CONFLICT`、`JSONB`、`pg_trgm`、部分索引、`FOR UPDATE` 子句）；
- 团队已经有清晰的 SQL 规范与 `sqlx::test` 测试体系；
- 不希望引入同步/异步桥接或额外运行时适配。

## H.5 BookHub 为什么保持 SQLx

对照第 16、17、25 章的代码就能看出原因：

- **借阅事务**：用户级/图书级咨询锁 + 原子选副本 `FOR UPDATE SKIP LOCKED` + 部分唯一索引冲突映射，全部依赖精确 SQL 语义；
- **预约不变量**：`active_ready <= available_copies` 需要在图书锁下执行多条带条件的 UPDATE/SELECT，ORM 的实体生命周期抽象帮不上忙，反而增加绕开 ORM 的成本；
- **热榜与统计聚合**：相关子查询、`COUNT(*)::int`、`ON CONFLICT DO UPDATE`、trigram 索引，SQLx 写法可以直接贴进 `psql` 做 `EXPLAIN`；
- **测试**：`#[sqlx::test]` 与 `sqlx::migrate!` 同一套 SQL 迁移，零额外适配。

如果换成 SeaORM/Diesel，业务正确性不会自动提高，只是把一部分 SQL 样板换成实体样板；而本书最想讲清楚的「数据库在并发和性能上到底发生了什么」反而被藏起来了。

## H.6 如果团队决定迁移：建议路径

不要一次性重写。推荐按模块、低风险优先渐进迁移：

1. **立边界**：保留 `modules/<domain>/{handler,service,repo}` 分层；`repo` 对外暴露领域 DTO/记录，不暴露 `ActiveModel`/Diesel 表类型，后续可逐个模块切换实现；
2. **先易后难**：从 `authors`、`categories`、`reviews` 这类 CRUD 模块开始试点 ORM；`loans`、`reservations` 的事务与锁逻辑继续用 SQLx（或 ORM 的 raw SQL 接口）；
3. **统一迁移归属**：只保留一套迁移工具（要么 SQL 文件 + `sqlx::migrate!`，要么 ORM 迁移）；混用两套迁移会破坏测试建库与生产升级的可预测性；
4. **统一测试造库方式**：若保留 SQL 迁移，可继续用 `#[sqlx::test]`（SeaORM 可直接复用同一 `PgPool`/连接）；若改用 ORM 迁移，则在测试夹具里运行同一套迁移，避免 schema 漂移；
5. **验证收益**：对比同一接口迁移前后的代码行数、编译时间、查询次数（是否出现 N+1）、`EXPLAIN` 计划与延迟；用第 25 章的基准与压测方法给出数据，而不是凭感觉；
6. **保留逃生口**：明确约定复杂查询/批处理/锁逻辑允许直接写原生 SQL，并在代码评审中记录原因。

## H.7 选型速查清单

| 如果你的第一优先级是… | 建议 |
|---|---|
| SQL 完全可控、复杂查询、并发锁、性能调优 | **SQLx**（BookHub 的选择） |
| 异步栈 + 快速开发 CRUD 后台、实体关系清晰 | **SeaORM** |
| 编译期最强类型安全、同步代码、SQLite/PostgreSQL 多库 | **Diesel**（或 `diesel-async`） |
| 小团队、业务简单、想少写 SQL | SeaORM 或 Diesel 均可，先做小范围试点 |
| 已有 SQLx 项目且运行良好 | 不必迁移；按需补充代码生成或查询辅助工具即可 |

## H.8 练习

1. 在独立分支用 SeaORM 实现 `GET /api/v1/books`（含关键字、作者、分类过滤、分页与可借副本数），与现有 SQLx 实现对比代码行数、生成 SQL 与 `EXPLAIN` 结果。
2. 用 Diesel 实现 `authors` 与 `categories` 的 CRUD，并把测试改为在测试库上执行 Diesel 迁移；记录与 `#[sqlx::test]` 的体验差异。
3. 给 BookHub 写一份简短的 ADR（模板见第 29 章）：记录「为什么主线选择 SQLx」「未来在什么条件下会重新评估 ORM」。
