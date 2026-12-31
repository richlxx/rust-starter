# 附录 C 数据库设计

BookHub 使用 PostgreSQL 17，所有迁移位于 `code/bookhub/migrations/`，由 sqlx 在应用启动时按编号顺序执行，并在 `_sqlx_migrations` 表记录版本与校验和。**已发布的迁移不可修改**，结构变更一律新增迁移文件。

## C.1 迁移文件

| 版本 | 文件 | 内容 |
|---|---|---|
| 0001 | `0001_init.sql` | 10 张核心表、外键、CHECK 约束、初始索引与部分唯一索引 |
| 0002 | `0002_fine_bigint.sql` | 将 `loans.overdue_fine_cents` 从 `INTEGER` 改为 `BIGINT`（第 16 章修复 sqlx 类型不匹配） |
| 0003 | `0003_perf_indexes.sql` | 热榜/预约清理/审计筛选索引与 `pg_trgm` 模糊搜索 GIN 索引（第 25 章） |

## C.2 实体关系总览

```text
users (1) ───< loans >─── (1) books >─── (1) authors
   │                │            │
   │                └──< book_copies (1)
   │                             │
   ├──< reservations >───────────┤
   ├──< reviews >────────────────┤
   ├──< audit_logs (actor_id 可空 SET NULL)
   │
   └──< loans / reservations / reviews（user_id）

categories (1) ──< books（category_id SET NULL）
daily_stats：每日聚合快照（独立表，按 stat_date 主键）
```

> 图中 `─<` 表示一对多，`>──` 表示多对一；`books` 通过 `book_copies` 管理实体库存，`loans` 关联到具体副本。

## C.3 表结构

### users（用户）

| 列 | 类型 | 约束/说明 |
|---|---|---|
| `id` | UUID | PK，应用侧 UUID v7 |
| `username` | VARCHAR(32) | NOT NULL UNIQUE（注册时统一小写） |
| `email` | VARCHAR(255) | NOT NULL UNIQUE（统一小写） |
| `password_hash` | TEXT | NOT NULL，Argon2id PHC 字符串 |
| `role` | VARCHAR(16) | NOT NULL DEFAULT 'member'，CHECK (`member`/`admin`) |
| `status` | VARCHAR(16) | NOT NULL DEFAULT 'active'，CHECK (`active`/`disabled`) |
| `created_at` / `updated_at` | TIMESTAMPTZ | 默认 now() |

### authors（作者）

| 列 | 类型 | 约束/说明 |
|---|---|---|
| `id` | UUID | PK |
| `name` | VARCHAR(120) | NOT NULL；ch25 新增 `authors_name_trgm_idx` GIN 索引 |
| `bio` | TEXT | NOT NULL DEFAULT '' |
| `created_at` | TIMESTAMPTZ | 默认 now() |

### categories（分类）

| 列 | 类型 | 约束/说明 |
|---|---|---|
| `id` | UUID | PK |
| `name` | VARCHAR(60) | NOT NULL UNIQUE |
| `created_at` | TIMESTAMPTZ | 默认 now() |

### books（图书/书目元数据）

| 列 | 类型 | 约束/说明 |
|---|---|---|
| `id` | UUID | PK |
| `isbn` | VARCHAR(20) | UNIQUE（允许 NULL） |
| `title` | VARCHAR(200) | NOT NULL |
| `author_id` | UUID | NOT NULL REFERENCES authors(id) ON DELETE RESTRICT |
| `category_id` | UUID | REFERENCES categories(id) ON DELETE SET NULL |
| `publisher` | VARCHAR(120) | 可空 |
| `published_year` | SMALLINT | 可空；应用校验 1000~2100 |
| `description` | TEXT | NOT NULL DEFAULT '' |
| `cover_url` | TEXT | 可空；本地 `/uploads/<uuid>.<ext>` |
| `rating_sum` / `rating_count` | INTEGER | 评分冗余聚合，评论增删改时增量维护 |
| `created_at` / `updated_at` | TIMESTAMPTZ | 默认 now() |

初始索引：`books_title_idx (lower(title))`、`books_author_idx (author_id)`、`books_category_idx (category_id)`；ch25 新增 `books_title_trgm_idx`、`books_isbn_trgm_idx`（GIN trigram）。

### book_copies（实体副本 / 库存来源）

| 列 | 类型 | 约束/说明 |
|---|---|---|
| `id` | UUID | PK |
| `book_id` | UUID | NOT NULL REFERENCES books(id) ON DELETE CASCADE |
| `barcode` | VARCHAR(40) | NOT NULL UNIQUE |
| `status` | VARCHAR(16) | NOT NULL DEFAULT 'available'，CHECK (`available`/`borrowed`/`lost`/`repair`) |
| `created_at` / `updated_at` | TIMESTAMPTZ | 默认 now() |

索引：`book_copies_book_status_idx (book_id, status)`。可借副本数 = `status='available'` 的副本数。

### loans（借阅记录）

| 列 | 类型 | 约束/说明 |
|---|---|---|
| `id` | UUID | PK |
| `user_id` | UUID | NOT NULL REFERENCES users(id) ON DELETE RESTRICT |
| `book_id` | UUID | NOT NULL REFERENCES books(id) ON DELETE RESTRICT |
| `copy_id` | UUID | NOT NULL REFERENCES book_copies(id) ON DELETE RESTRICT |
| `status` | VARCHAR(16) | NOT NULL DEFAULT 'active'，CHECK (`active`/`returned`/`overdue`) |
| `borrowed_at` | TIMESTAMPTZ | NOT NULL DEFAULT now() |
| `due_at` | TIMESTAMPTZ | NOT NULL（借出时 `now() + loan_days`） |
| `returned_at` | TIMESTAMPTZ | 可空；CHECK (`returned_at IS NULL OR status = 'returned'`) |
| `renew_count` | INTEGER | NOT NULL DEFAULT 0（上限 `max_renews`，默认 1） |
| `overdue_fine_cents` | BIGINT | NOT NULL DEFAULT 0（0002 迁移改为 BIGINT） |
| `created_at` / `updated_at` | TIMESTAMPTZ | 默认 now() |

索引与关键约束：

- `loans_user_status_idx (user_id, status)`：我的借阅/活跃借阅计数；
- `loans_copy_open_unique (copy_id) WHERE status IN ('active','overdue')`：**同一副本同一时刻只能有一条未归还借阅**（并发借阅的最后防线）；
- `loans_open_due_idx (due_at) WHERE status IN ('active','overdue')`：逾期扫描部分索引；
- `loans_book_borrowed_idx (book_id, borrowed_at DESC)`（0003）：热榜 30 天借阅统计。

### reservations（预约队列）

| 列 | 类型 | 约束/说明 |
|---|---|---|
| `id` | UUID | PK |
| `book_id` | UUID | NOT NULL REFERENCES books(id) ON DELETE CASCADE |
| `user_id` | UUID | NOT NULL REFERENCES users(id) ON DELETE CASCADE |
| `status` | VARCHAR(16) | NOT NULL DEFAULT 'waiting'，CHECK (`waiting`/`ready`/`fulfilled`/`cancelled`/`expired`) |
| `created_at` | TIMESTAMPTZ | 默认 now()（排队顺序依据 `(created_at, id)`） |
| `ready_at` | TIMESTAMPTZ | 提升为 ready 的时间 |
| `expires_at` | TIMESTAMPTZ | ready 的取书期限（`ready_at + reservation_hold_days`） |
| `updated_at` | TIMESTAMPTZ | 默认 now() |

索引与约束：

- `reservations_queue_idx (book_id, status, created_at)`：队列查询；
- `reservations_user_book_open_unique (book_id, user_id) WHERE status IN ('waiting','ready')`：同一用户对同一书仅一个进行中预约；
- `reservations_ready_expires_idx (expires_at) WHERE status = 'ready'`（0003）：过期清理任务部分索引。

核心不变量：`active_ready (status='ready' 且未过期) <= available_copies`。借书/还书/取消/定时清理都必须维护该不变量（详见第 17、23 章）。

### reviews（评论评分）

| 列 | 类型 | 约束/说明 |
|---|---|---|
| `id` | UUID | PK |
| `book_id` | UUID | NOT NULL REFERENCES books(id) ON DELETE CASCADE |
| `user_id` | UUID | NOT NULL REFERENCES users(id) ON DELETE CASCADE |
| `rating` | SMALLINT | NOT NULL CHECK (1..5) |
| `content` | TEXT | NOT NULL DEFAULT '' |
| `created_at` / `updated_at` | TIMESTAMPTZ | 默认 now() |

约束：`UNIQUE (book_id, user_id)`；索引 `reviews_book_idx (book_id)`。评论创建/修改/删除在同一事务内增量更新 `books.rating_sum` 与 `rating_count`，并失效图书详情缓存。

### audit_logs（审计日志）

| 列 | 类型 | 约束/说明 |
|---|---|---|
| `id` | UUID | PK |
| `actor_id` | UUID | REFERENCES users(id) ON DELETE SET NULL（匿名/已删用户仍保留记录） |
| `actor_name` | VARCHAR(64) | NOT NULL DEFAULT ''（冗余快照） |
| `action` | VARCHAR(64) | NOT NULL（由 METHOD + 资源类型生成） |
| `resource_type` | VARCHAR(32) | NOT NULL |
| `resource_id` | VARCHAR(64) | 可空 |
| `detail` | JSONB | NOT NULL DEFAULT '{}'，包含 method/path/status/request_id（不存请求体） |
| `created_at` | TIMESTAMPTZ | 默认 now() |

索引：`audit_logs_created_idx (created_at DESC)`；ch25 新增 `actor_id` / `action` / `resource_type` 与 `created_at DESC` 组合索引。

### daily_stats（每日统计快照）

| 列 | 类型 | 约束/说明 |
|---|---|---|
| `stat_date` | DATE | PK（UTC 自然日） |
| `loans_created` | INTEGER | 当日借出数 |
| `loans_returned` | INTEGER | 当日归还数 |
| `loans_overdue` | INTEGER | 到期日为该日且已逾期/逾期归还数 |
| `reservations_created` | INTEGER | 当日新建预约数 |
| `new_users` | INTEGER | 当日注册用户数 |
| `updated_at` | TIMESTAMPTZ | 默认 now() |

由第 23 章 `jobs::stats::rollup_day` 通过 `INSERT ... ON CONFLICT (stat_date) DO UPDATE` 幂等写入；管理员接口 `GET /api/v1/admin/stats/overview` 读取最近 7 天。

## C.4 全局约定与并发控制

- **主键**：应用侧生成 UUID v7（时间有序，写入局部性好，避免暴露自增 ID 枚举）；
- **金额**：整数「分」（`BIGINT`），避免浮点误差；
- **时间**：统一 `TIMESTAMPTZ` + 应用侧 UTC；统计日期按 UTC 计算；
- **状态字段**：`VARCHAR + CHECK` 约束，应用侧映射枚举/常量；避免 PostgreSQL ENUM 迁移麻烦；
- **锁顺序**（防止死锁的全局约定）：
  1. 借阅 `borrow_book`：用户咨询锁 `user:{id}` → 图书咨询锁 `book:{id}` → 预约/副本行锁；
  2. 取消预约 `cancel`：先无锁预读 `book_id` → 图书咨询锁 → 预约行锁；
  3. 还书 / 续借：借阅行锁 → 图书咨询锁（还书）→ 预约行锁；
  4. 预约过期清理：`job:reservation_sweep` 任务锁 → 按 `book_id` 升序加图书咨询锁 → 预约行；
  5. 逾期扫描 / 统计聚合：各自 `job:*` 事务级咨询锁。
- **咨询锁键**：`hashtextextended('book:{uuid}' | 'user:{uuid}' | 'job:{name}', 0)`；事务级 `pg_advisory_xact_lock` / `pg_try_advisory_xact_lock`，随事务结束自动释放；
- **原子选副本**：`UPDATE book_copies SET status='borrowed' WHERE id = (SELECT id FROM book_copies WHERE book_id=$1 AND status='available' ORDER BY id FOR UPDATE SKIP LOCKED LIMIT 1) RETURNING id`；
- **并发安全组合**：咨询锁 + 行锁 + 部分唯一索引 + 可重试冲突映射（应用层把 23505 等翻译为业务 409）。

## C.5 备份、迁移与演进

- **备份**：本地 `pg_dump -U bookhub -d bookhub -Fc > bookhub.dump`；生产启用自动备份 + WAL 归档/PITR；
- **迁移规范**：只追加、不修改历史；DDL 尽量幂等（`IF NOT EXISTS`）；大表索引使用 `CONCURRENTLY` 并在维护窗口执行；向后兼容的 Expand-Contract（见第 27 章）；
- **分区与归档**：`loans`、`audit_logs` 数据量大后按时间分区，冷数据归档；
- **常用排查 SQL**：

```sql
-- 查看索引使用情况
SELECT relname, indexrelname, idx_scan
FROM pg_stat_user_indexes ORDER BY idx_scan ASC;

-- 查看当前锁等待
SELECT pid, wait_event_type, wait_event, pg_blocking_pids(pid)
FROM pg_stat_activity WHERE wait_event_type IS NOT NULL;

-- 查看未归还借阅与逾期分布
SELECT status, count(*) FROM loans GROUP BY status;

-- 查看预约各状态数量
SELECT status, count(*) FROM reservations GROUP BY status;
```
