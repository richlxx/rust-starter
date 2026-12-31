# 第 16 章 借阅核心：事务与并发控制

> **本章目标**
>
> - 实现副本入库（`book_copies`）与借书、还书、续借完整的业务闭环
> - 理解为什么借书必须放在数据库事务里，以及 `sqlx::Transaction` 的生命周期
> - 用**咨询锁 + 行锁 + `FOR UPDATE SKIP LOCKED` + 部分唯一索引**四层防线解决并发超借
> - 掌握归还时逾期罚金的计算与实时展示
> - 用 `tokio::task::JoinSet` 写真正的并发集成测试，验证不变量

本章对应代码：`code/bookhub/src/modules/{copies,loans}/`、`migrations/0002_fine_bigint.sql`、`tests/loans.rs`（tag `ch16`）。

---

## 16.1 业务规则与状态机

到第 15 章为止，“图书（`books`）”只是书目信息，真正能被借走的是它的实体副本（`book_copies`）。先理清两条状态线。

**副本状态**（`book_copies.status`）：

```text
            借书（选副本）                还书（释放副本）
[available] ──────────────► [borrowed] ──────────────────► [available]
     │                                                          ▲
     │ 管理员手工标记                                            │ 管理员修复/找回
     └──────────────► [lost] / [repair] ────────────────────────┘
```

- `borrowed` 只由借阅流程维护，管理员不能手工设置；
- `lost` / `repair` 可由管理员设置，但**借出中的副本不允许改状态**（账实不符），必须先归还。

**借阅状态**（`loans.status`）：

```text
active ──(到期未还，第 23 章后台任务扫描)──► overdue
  │                                             │
  └──────────── 归还（结算罚金）───────────────┴──► returned
```

- `renew` 只延长 `due_at`、增加 `renew_count`，不改变状态；
- 是否“已逾期”在响应里用 `is_overdue` 实时计算（`due_at < now()` 且未归还），不依赖后台任务是否已把状态刷成 `overdue`。

**借书规则**（全部在 `borrow_book` 里检查，参数来自 `config/default.toml` 的 `[loan]` 段）：

| 规则 | 失败状态码 | 错误码 |
|---|---|---|
| 账号必须存在且 `active`（令牌签发后可能被禁用） | 403 | `USER_DISABLED` |
| 图书必须存在 | 404 | `NOT_FOUND` |
| 未归还借阅数 < `max_active_loans`（默认 5） | 409 | `LOAN_LIMIT_EXCEEDED` |
| 不能有已过期的未还借阅 | 409 | `OVERDUE_LOANS_EXIST` |
| 同一本书不能重复借（未还状态下） | 409 | `ALREADY_BORROWED` |
| 至少有一个 `available` 副本 | 409 | `NO_AVAILABLE_COPY` |

**续借规则**：只限本人或管理员；已归还 / 已逾期 / 超过 `max_renews`（默认 1 次）都拒绝；每次续借把 `due_at` 延长 `loan_days`（默认 30 天）。

**新增接口一览**：

| 方法 | 路径 | 权限 | 说明 |
|---|---|---|---|
| `POST` | `/api/v1/books/{book_id}/copies` | 管理员 | 副本入库，请求体 `{ "barcode": "..." }` |
| `GET` | `/api/v1/books/{book_id}/copies` | 管理员 | 查看某书的全部副本 |
| `PATCH` | `/api/v1/copies/{id}/status` | 管理员 | 修改副本状态（`available`/`lost`/`repair`） |
| `POST` | `/api/v1/loans` | 登录用户 | 借书，请求体 `{ "book_id": "..." }`，返回 201 |
| `POST` | `/api/v1/loans/{id}/return` | 借阅人 / 管理员 | 还书，结算逾期罚金 |
| `POST` | `/api/v1/loans/{id}/renew` | 借阅人 / 管理员 | 续借 |
| `GET` | `/api/v1/users/me/loans` | 登录用户 | 我的借阅（`status`/`book_id`/分页） |
| `GET` | `/api/v1/loans` | 管理员 | 全部借阅（`status`/`user_id`/`book_id`/分页） |

`LoanResponse` 除了借阅本身字段，还带三个计算字段：`is_overdue`（是否已逾期）、`overdue_fine_cents`（归还时结算的罚金，未还时为 0）、`current_fine_cents`（当前应付罚金：未还按当前时间实时估算，已还取结算值）。

---

## 16.2 为什么借书必须是一个事务

一次借书要改动多张表：

1. 读取用户状态、图书、借阅规则相关计数；
2. 把某个 `book_copies` 从 `available` 改成 `borrowed`；
3. 往 `loans` 插入一条新记录。

如果不用事务，任何一步失败或中途崩溃都会留下坏数据：副本被标记为借出却没有借阅记录（书“消失”了），或者一条借阅记录指向的副本其实还是 `available`（同一本书被借两次）。

用 SQLx 开启事务非常直接：

```rust
let mut tx = state.db.begin().await?;
// ... 所有 SQL 都通过 &mut tx 执行 ...
tx.commit().await?;
```

`tx` 是 RAII 守卫：**只要没有显式 `commit()`，离开作用域时 Drop 会回滚**。所以代码里大量 `return Err(...)` 提前返回是安全的——事务自动回滚，不会留下半截写入。这一点和 C++ 的 `std::unique_lock` / scope guard 思路一致，但 SQLx 需要异步地把回滚指令发给数据库，因此别忘了在成功路径上显式 `tx.commit().await?`。

一个真实踩过的坑：在写 `copies::service::update_status` 第一版时，事务里先 `SELECT ... FOR UPDATE` 锁住副本，随后却调用了 `repo::update_status(pool, ...)`——**更新走的是连接池，不在事务里**，提交事务也不会包含它。修复后把 `repo::update_status` 改成接收 `&mut PgConnection`，在事务内执行：

```rust
let mut tx = pool.begin().await?;
let Some(copy) = repo::find_for_update(&mut tx, copy_id).await? else { ... };
if copy.status == "borrowed" || repo::has_open_loan(&mut tx, copy_id).await? {
    return Err(AppError::conflict("COPY_HAS_OPEN_LOAN", "副本借出中，请先归还再修改状态"));
}
let updated = repo::update_status(&mut tx, copy_id, status).await?
    .ok_or_else(|| AppError::NotFound(format!("副本 {copy_id} 不存在")))?;
tx.commit().await?;
```

**经验法则**：事务内的每一条 SQL（包括读）都应该用同一个 `&mut tx`（或 `&mut PgConnection`）执行；repo 层函数要么统一接收连接、要么统一接收池，不要混用。

---

## 16.3 并发问题：三个经典竞态

PostgreSQL 默认隔离级别是 **READ COMMITTED**。在这个级别下，“先 SELECT 检查条件，再 INSERT/UPDATE” 会产生竞态：

**竞态一：同一副本被两个读者同时借走（超借）**

```text
事务 A: SELECT id FROM book_copies WHERE book_id=X AND status='available' LIMIT 1  → copy1
事务 B: SELECT id FROM book_copies WHERE book_id=X AND status='available' LIMIT 1  → copy1（A 还没提交）
事务 A: UPDATE book_copies SET status='borrowed' WHERE id=copy1; INSERT INTO loans ...
事务 B: UPDATE ... WHERE id=copy1; INSERT INTO loans ...  → 同一个副本出现两条借阅记录！
```

**竞态二：用户并发借书绕过数量上限**

用户当前已借 4 本（上限 5），同时发出两个借书请求。两个事务都在对方插入前 `count(*)` 得到 4，于是都通过检查，最终借到 6 本。

**竞态三：两个用户并发借同一本书的唯一副本，同时通过“有可用副本”检查**

结果一个成功、一个在更新副本时“失败”却没被妥善处理，甚至两边都插入借阅记录。

解决办法不是在应用层加一把 `Mutex`——那只在**单进程**内有效，多副本部署或以后多实例运行时立刻失效。我们要把并发控制下沉到数据库，并按成本和影响范围分层：

| 防线 | 作用 | 本章实现 |
|---|---|---|
| 条件更新 / 行锁 | 让“选副本 + 改状态”成为原子操作 | `UPDATE ... WHERE id = (SELECT ... FOR UPDATE SKIP LOCKED LIMIT 1)` |
| 事务级咨询锁 | 串行化同一用户的借阅请求（保护计数类规则） | `pg_advisory_xact_lock(hashtextextended($1, 0))` |
| 部分唯一索引 | 数据库层硬约束：同一副本同时只允许一条未归还借阅 | `loans_copy_open_unique`（第 12 章已建） |
| 错误码映射 | 最后防线被触发时把 `23505` 翻译成业务错误 | `NO_AVAILABLE_COPY` / `COPY_ALREADY_BORROWED` |

---

## 16.4 借书实现：锁顺序与 SQL 细节

`modules/loans/service.rs` 中 `borrow_book` 的完整流程：

```rust
pub async fn borrow_book(
    state: &AppState,
    user_id: Uuid,
    payload: BorrowRequest,
) -> Result<LoanResponse, AppError> {
    let loan_cfg = &state.config.loan;
    let mut tx = state.db.begin().await?;

    // 1. 咨询锁：同一用户的借阅请求串行化（保证并发下额度/重复借阅检查仍然准确）
    repo::lock_user(&mut tx, user_id).await?;
    // 2. 图书级锁：为第 17 章的预约名额分配预留一致的锁顺序（用户锁 → 图书锁）
    repo::lock_book(&mut tx, payload.book_id).await?;

    // 3. 用户状态：令牌签发后账号可能被禁用，这里以数据库为准
    match repo::user_status(&mut tx, user_id).await?.as_deref() {
        Some("active") => {}
        Some(_) => return Err(AppError::forbidden("USER_DISABLED", "账号已被禁用")),
        None => return Err(AppError::unauthorized("USER_NOT_FOUND", "用户不存在")),
    }
    if !repo::book_exists(&mut tx, payload.book_id).await? {
        return Err(AppError::NotFound(format!("图书 {} 不存在", payload.book_id)));
    }

    // 4. 业务规则检查（user 锁保证这些计数不会被同一用户的并发请求绕过）
    // max_active_loans / has_overdue / has_open_loan_for_book ...
    // 5. 原子选副本
    let Some(copy_id) = repo::pick_available_copy(&mut tx, payload.book_id).await? else {
        return Err(AppError::conflict("NO_AVAILABLE_COPY", "暂无可借副本"));
    };
    // 6. 插入借阅记录（部分唯一索引兜底）
    let loan_id = Uuid::now_v7();
    repo::insert_loan(&mut tx, loan_id, user_id, payload.book_id, copy_id, loan_cfg.loan_days)
        .await.map_err(map_loan_error)?;
    // 7. 读回视图、提交
    let record = repo::find_record(&mut tx, loan_id).await?...;
    tx.commit().await?;
    Ok(LoanResponse::from_record(record, loan_cfg.daily_fine_cents, Utc::now()))
}
```

（上面为便于阅读省略了部分 `?` 与错误分支，完整代码见仓库。）

### 16.4.1 咨询锁：`pg_advisory_xact_lock`

```sql
SELECT pg_advisory_xact_lock(hashtextextended($1, 0))
```

- 绑定参数是 `format!("user:{user_id}")` / `format!("book:{book_id}")`，`hashtextextended` 把文本哈希成 64 位整数作为锁键；
- `_xact_` 表示**事务结束（提交或回滚）自动释放**，不需要（也无法）手动解锁——进程崩溃也不会留下死锁，这是它比应用层锁可靠的根本原因；
- 锁是数据库级的，跨进程、跨实例生效；
- 两个不同键哈希碰撞只会导致无关请求偶尔多串行一次，不影响正确性。

**为什么要同时锁用户和图书？**

- 用户锁保护“计数类规则”：没有它，同一用户的 10 个并发请求可以同时读到 `count=4`，全部通过上限检查；
- 图书锁保护的是下一章的预约逻辑（归还时分配预约名额、借书时检查预约），同时让同一本书的借阅天然有序。它会让“同一本书的热点借阅”串行，这是为规则正确性付出的合理成本——对绝大多数图书馆场景，每秒几百次借同一本书已经足够；
- **锁顺序必须全局一致**：借书是「用户锁 → 图书锁」。归还/续借不拿用户锁，所以不会形成环，不会死锁。如果以后增加“用户锁 → 图书锁”以外的路径，一定要先画出锁依赖图。

### 16.4.2 原子选副本：`FOR UPDATE SKIP LOCKED`

```sql
UPDATE book_copies SET status = 'borrowed', updated_at = now()
WHERE id = (
    SELECT id FROM book_copies
    WHERE book_id = $1 AND status = 'available'
    ORDER BY created_at, id
    FOR UPDATE SKIP LOCKED
    LIMIT 1
)
RETURNING id
```

逐层拆解：

- 子查询 `SELECT ... FOR UPDATE` 给选中的副本行加行锁；
- `SKIP LOCKED` 让其他并发事务**跳过已被锁住的行**，而不是排队等待——每个事务都能立刻拿到一个不同的副本；
- 外层 `UPDATE` 直接在第一句里完成状态修改，没有“先查后改”的窗口；
- 选不到可用副本时返回 `NULL`，SQLx 的 `fetch_optional` 得到 `None`，对应 409 `NO_AVAILABLE_COPY`；
- `ORDER BY created_at, id` 保证先入库的副本先被借出（FIFO），`id` 作为稳定的次序键（UUID v7 本身也随时间递增）。

一个值得知道的细节：在“只有一个副本、两个事务同时到达”时，`SKIP LOCKED` 会让后到的事务**立刻失败**而不是等对方提交——如果先到的事务最终回滚，后到者已经收到“暂无可借副本”。这是吞吐与精确度之间的权衡；本章因为前面还有图书级咨询锁，同一本书的借阅实际不会撞到这种情况，`SKIP LOCKED` 是去掉图书锁或跨书共享队列时仍然成立的通用写法。

### 16.4.3 最后防线：部分唯一索引

第 12 章建表时我们写过一个部分唯一索引：

```sql
CREATE UNIQUE INDEX loans_copy_open_unique
    ON loans (copy_id) WHERE status IN ('active', 'overdue');
```

即使上面的锁全部被错误绕过（比如未来有人重构漏了锁），数据库也会用 `23505` 唯一冲突拒绝第二条未归还借阅。`map_loan_error` 把它翻译为 409 `COPY_ALREADY_BORROWED`。这就是“**约束放在数据库里，代码只是让它更友好**”的设计思想。

### 16.4.4 插入时间用数据库时钟

`insert_loan` 中：

```sql
INSERT INTO loans (id, user_id, book_id, copy_id, status, borrowed_at, due_at)
VALUES ($1, $2, $3, $4, 'active', now(), now() + make_interval(days => $5))
```

两个时间都由数据库的 `now()` 生成，好处是**同一条语句里 `borrowed_at` 与 `due_at` 必然精确相差 `loan_days` 天**，不受应用服务器与数据库时钟偏差影响。`now()` 在 PostgreSQL 里返回的是当前**事务开始时间**，同一事务内多次调用值相同；想要墙上时钟用 `clock_timestamp()`。另外注意 `make_interval(days => $5)` 的参数是 `int4`，Rust 侧绑定 `loan_days as i32`，避免 `bigint` 与 `int4` 的类型不匹配。

---

## 16.5 还书与续借：行锁保护的状态迁移

还书（`return_loan`）和续借（`renew_loan`）都作用于**已有的一条借阅记录**，用 `SELECT * FROM loans WHERE id = $1 FOR UPDATE` 给这一行加行锁：

```rust
let Some(loan) = repo::find_loan_for_update(&mut tx, loan_id).await? else {
    return Err(AppError::NotFound(format!("借阅记录 {loan_id} 不存在")));
};
if loan.user_id != auth.id && auth.role != "admin" {
    return Err(AppError::forbidden("FORBIDDEN", "只能归还自己的借阅"));
}
if loan.status == "returned" {
    return Err(AppError::conflict("LOAN_ALREADY_RETURNED", "该借阅已归还"));
}

let returned_at = Utc::now();
let fine_cents = compute_fine(loan.due_at, returned_at, loan_cfg.daily_fine_cents);
repo::close_loan(&mut tx, loan_id, returned_at, fine_cents).await?;
repo::release_copy(&mut tx, loan.copy_id).await?;
```

`FOR UPDATE` 让两个“同时点归还”的请求串行：后到的事务会等前一个提交后读到 `status='returned'`，得到 409 `LOAN_ALREADY_RETURNED`，不会重复释放副本或重复结算。

**逾期罚金的计算**（`modules/loans/model.rs`）：

```rust
/// 计算逾期罚金：不足一天按一天（向上取整），返回分。
pub fn compute_fine(due_at: DateTime<Utc>, end: DateTime<Utc>, daily_fine_cents: i64) -> i64 {
    if end <= due_at {
        return 0;
    }
    let overdue_seconds = (end - due_at).num_seconds();
    let days = (overdue_seconds + 86_399) / 86_400;
    days * daily_fine_cents
}
```

金额全程用**整数「分」**表示，不用浮点。`(seconds + 86_399) / 86_400` 是整数向上取整的经典写法（`ceil(seconds / 86400)`）：超时 1 秒算 1 天，超时正好 24 小时算 1 天，超时 24 小时零 1 秒算 2 天。三个边界都有单元测试覆盖（`no_fine_before_due`、`partial_day_counts_as_full_day`、`multiple_days`）。

续借在同样的行锁下依次检查：已归还 → `LOAN_ALREADY_RETURNED`；`due_at <= now()` → `LOAN_OVERDUE`；`renew_count >= max_renews` → `RENEW_LIMIT_REACHED`；通过后执行：

```sql
UPDATE loans SET due_at = due_at + make_interval(days => $2),
                 renew_count = renew_count + 1, updated_at = now()
WHERE id = $1
```

注意续借只检查 `status == "returned"` 和 `due_at <= now()`，不要求 `status == "active"`——因为定时任务把状态标成 `overdue` 之前和之后，逾期判断的语义都应该是“看时间”。到了第 17 章，这里还会加一条规则：**该书有人预约时禁止续借**（`RESERVATION_EXISTS`）。

关于时间源的一点说明：借出时间用数据库 `now()`，归还时间用应用 `Utc::now()` 并绑定回数据库。测试时我们踩到过容器与宿主机几百毫秒时钟偏差导致的边界抖动——测试把逾期时长设成 2.5 天，让向上取整稳定为 3 天。生产环境更严谨的做法是统一以数据库时间为准（例如归还语句里直接用 `now()` 计算），或者确保所有节点启用 NTP。

**借阅列表**复用第 15 章的模式：`QueryBuilder` 拼接可选过滤条件 `user_id` / `book_id` / `status`，`status` 在 service 层做白名单校验（非法值 400 `INVALID_STATUS`），`ORDER BY l.borrowed_at DESC, l.id DESC`，分页字段平铺在 `LoanListQuery` 里（回避 `serde_urlencoded` 不支持 `flatten` 的老问题）。列表视图通过 `LOAN_VIEW_SELECT` 关联 `users`、`books`、`book_copies` 一次带回用户名、书名、条码；`LoanResponse::from_record` 在 Rust 侧计算 `is_overdue` 和 `current_fine_cents`。

---

## 16.6 副本管理（`modules/copies`）

`copies` 模块结构与其他模块一致（`model / dto / repo / service / handler / routes`），要点有三个：

1. **入库**：`POST /books/{book_id}/copies`，条形码 3~40 字符；条码全局唯一，`23505` 映射为 409 `BARCODE_TAKEN`；图书不存在时外键 `23503` 映射为 404。
2. **状态修改**：`PATCH /copies/{id}/status` 只接受 `available`、`lost`、`repair` 三个白名单值，`borrowed` 由借阅流程维护（传 `borrowed` 返回 400 `INVALID_STATUS`）；事务内 `FOR UPDATE` 锁住副本行，若其当前为 `borrowed` 或存在未归还借阅，返回 409 `COPY_HAS_OPEN_LOAN`。
3. **列表**：`GET /books/{book_id}/copies` 先确认图书存在（否则 404），再按 `created_at, id` 返回副本数组。

所有接口都要求 `AdminUser` 提取器，普通读者调用得到 403。

---

## 16.7 测试：并发借阅验证不变量

新增 `tests/loans.rs` 共 6 个集成测试，覆盖生命周期、并发、规则、续借、副本管理和权限边界。

最有价值的是并发测试 `concurrent_borrows_never_exceed_copies`：3 个副本，10 个读者**同时**发起借书请求。

```rust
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

let mut succeeded_copies = Vec::new();
let mut conflict_codes = Vec::new();
while let Some(result) = set.join_next().await {
    let (status, body) = result.unwrap();
    if status == StatusCode::CREATED {
        succeeded_copies.push(body["copy_id"].as_str().unwrap().to_owned());
    } else {
        assert_eq!(status, StatusCode::CONFLICT, "非预期响应: {body}");
        conflict_codes.push(body["error"]["code"].as_str().unwrap().to_owned());
    }
}
```

断言了四件事：

- 恰好 3 个请求返回 201，另外 7 个全部是 409 `NO_AVAILABLE_COPY`；
- 3 个成功请求拿到的 `copy_id` 两两不同；
- 数据库里该书未归还借阅恰好 3 条；
- 图书详情里的 `available_copies` 变成 0。

这些请求走的是真实的路由、真实的 PostgreSQL 连接池，每个任务通过 `build_router(state.clone()).oneshot(...)` 独立进入服务，和线上并发行为一致。

其他测试关注点：

- `borrow_and_return_lifecycle`：验证 `due_at - borrowed_at == 30 天`、副本数 0→1 的变化、重复归还 409、他人代还 403、管理员代还 200、普通用户访问管理员列表 403；
- `borrow_rules_limit_duplicate_and_overdue`：验证第 6 本触发 `LOAN_LIMIT_EXCEEDED`、同书重复借 `ALREADY_BORROWED`、把一笔借阅改为逾期 2.5 天后借新书触发 `OVERDUE_LOANS_EXIST`、列表实时罚金 300 分、归还结算 300 分、逾期解除后恢复借阅；
- `renew_rules_and_limit`：续借后 `due_at` 精确增加 30 天、`renew_count` 为 1、再次续借 `RENEW_LIMIT_REACHED`、已归还/已逾期续借分别得到 `LOAN_ALREADY_RETURNED` / `LOAN_OVERDUE`；
- `copy_management_and_status_rules`：入库权限与校验、重复条码、借出中禁止改状态、维修与恢复、404；
- `borrow_permissions_and_validation`：未登录 401、图书不存在 404、非法 `status` 过滤值 400、**令牌签发后账号被禁用**借书返回 403 `USER_DISABLED`。

**一个关于 SQLx 严格类型检查的插曲**：`loans.overdue_fine_cents` 在 `0001_init.sql` 里是 `INTEGER`，而 Rust 结构体字段是 `i64`，运行时 SQLx 直接报列解码错误：

```text
mismatched types; Rust type `i64` (as SQL type `INT8`) is not compatible with SQL type `INT4`
```

SQLx 不会像某些 ORM 那样静默做整数拓宽。解决方式是新增一个迁移（而不是修改已经发布的 `0001`）：

```sql
-- migrations/0002_fine_bigint.sql
ALTER TABLE loans ALTER COLUMN overdue_fine_cents TYPE BIGINT;
```

`#[sqlx::test]` 会为每个测试创建独立数据库并自动执行全部迁移，所以测试直接验证了新迁移。这也顺便演示了**迁移的演进方式**：已提交的迁移文件视为不可变，结构变更追加新文件。

---

## 16.8 C++ 对照

| 概念 | C++ 做法 | Rust / Axum + SQLx 做法 |
|---|---|---|
| 事务 RAII | 手写 `try { ... commit(); } catch (...) { rollback(); }` 或 scope guard | `let mut tx = pool.begin().await?;`，未 `commit()` 时 Drop 自动回滚 |
| 互斥与并发 | `std::mutex` 只在进程内有效；`std::scoped_lock` 按固定顺序加锁防死锁 | `pg_advisory_xact_lock` 是数据库级锁，跨进程生效、事务结束自动释放；同样要约定加锁顺序 |
| “抢一个空闲资源” | 工作队列用原子操作 + CAS，或 `try_lock` 跳过忙碌项 | `UPDATE ... WHERE id = (SELECT ... FOR UPDATE SKIP LOCKED LIMIT 1) RETURNING id`，一条 SQL 完成“找 + 占” |
| 兜底约束 | 代码里 `assert` + 文档约定 | 部分唯一索引 `WHERE status IN ('active','overdue')`，数据库强制不变量 |
| 金额 | 用 `long long` 存分，或 `int64_t`；避免 `double` | 同样用 `i64` 存“分”，别用 `f64` |
| 严格类型 | SQLite C API 宽松；手写映射容易错宽度 | SQLx 严格校验 `INT4`/`INT8`，不匹配直接运行时报错，逼你把 schema 和类型对齐 |

---

## 16.9 常见坑

1. **事务里混用连接池**：前面 `copies::update_status` 的例子——`SELECT ... FOR UPDATE` 在事务里，`UPDATE` 却走了 `pool`，锁和更新不在同一个事务。检查方式很简单：事务内的 repo 调用参数必须是 `&mut tx`。
2. **在锁内做慢操作**：咨询锁和行锁都应在毫秒级事务内释放。不要在持有事务锁时调用外部 HTTP、写文件、发邮件。本章所有锁内操作都只是几条 SQL。
3. **忽略默认隔离级别**：`READ COMMITTED` 下“先读后写”的检查会被并发绕过；要么用锁/条件更新/唯一约束，要么显式使用 `SERIALIZABLE` 并处理 `40001` 序列化失败重试（复杂度高，本章没有采用）。
4. **`now()` 与 `clock_timestamp()` 混淆**：`now()` 是事务开始时间，整个事务内不变；需要每条语句的当前时间用 `clock_timestamp()`。
5. **`FOR UPDATE` 缺少索引或 LIMIT**：会对扫描到的所有行加锁，严重时锁全表；我们的子查询只选一行且带 `LIMIT 1`，`book_copies` 上有 `(book_id, status)` 索引。
6. **`SKIP LOCKED` 的语义**：它跳过的是“其他事务正在锁定的行”，不是“条件不满足的行”；并发单副本场景下后到事务会立即失败，而不是等待先到事务提交。
7. **`make_interval` 参数类型**：`days => $5` 需要 `int4`，绑定 `i64` 会类型不匹配；`loan_days as i32` 即可。
8. **锁顺序**：新增拿锁路径时先画依赖图；本章固定为「用户锁 → 图书锁」，归还/续借只锁借阅行。
9. **数据库类型与 Rust 类型不一致**：SQLx 严格解码，`INTEGER` ≠ `i64`；用新迁移修正 schema，而不是运行时强转。

---

## 16.10 小结与练习

本章完成了 BookHub 最核心的借阅闭环：

- 副本 `book_copies` 的入库与状态管理，`borrowed` 只能由借阅流程维护；
- 借书在一个事务里完成规则校验、原子选副本、插入借阅；用「用户咨询锁 → 图书咨询锁 → `FOR UPDATE SKIP LOCKED` → 部分唯一索引」四层防线保证并发正确；
- 还书与续借用行锁保护状态迁移，归还时按“不足一天算一天”结算逾期罚金，金额用整数分；
- 用 `JoinSet` 写了真正的并发测试，验证 10 个并发请求抢 3 个副本恰好成功 3 次；
- 学会了两条 SQLx 工程经验：事务内统一使用 `&mut tx`、schema 类型变更走新增迁移（`0002_fine_bigint.sql`）。

**练习**

1. 新增 `GET /api/v1/loans/{id}`：本人或管理员可查看单条借阅详情，其他人 403，不存在 404。
2. 借书时支持可选 `copy_id` 指定副本：如果该副本不存在、不可借或属于别的书，返回合适的 4xx；保持现有锁和规则不受影响。
3. 给续借加上“有人预约则拒绝”的预演：如果 `reservations` 表中该书存在 `waiting` 或 `ready` 记录，返回 409 `RENEW_BLOCKED_BY_RESERVATION`（为下一章做铺垫）。
4. 把并发测试改成 20 个请求抢 3 个副本，并额外创建一个 2 副本的书验证两个用户并发借“同一本书”时都能成功。
5. 思考题：如果去掉 `lock_user` 但保留其余所有防线，哪些规则会被并发绕过？请写一个测试复现“同一个用户并发借 6 本不同的书，最终借到超过 5 本”的现象。

下一章处理“借完之后”：评论评分与预约排队，并让还书动作与预约队列联动。
