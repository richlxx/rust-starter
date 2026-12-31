# 第 17 章 评论、评分与预约排队

> **本章目标**
>
> - 实现“每人每书一条评价”的评论模块：评分 1~5、内容校验、修改与删除
> - 在事务内用增量维护 `books` 上的评分聚合冗余列（`rating_sum` / `rating_count`），保证均值永不漂移
> - 实现预约排队：无可借副本时入队、先来先得、取消与过期，`queue_position` 实时计算
> - 让**借书 / 还书 / 续借**与预约队列联动：归还时分配待取名额、借书时校验预约优先权、续借被排队阻塞
> - 延续并扩展第 16 章的锁顺序规则，避免跨模块操作的死锁

本章对应代码：`code/bookhub/src/modules/{reviews,reservations}/`、`modules/loans/service.rs`（联动部分）、`tests/{reviews,reservations}.rs`（tag `ch17`）。

---

## 17.1 评论与评分：接口与规则

`reviews` 表在第 12 章已经建好：`UNIQUE (book_id, user_id)` 保证每人每书只有一条评价，`CHECK (rating BETWEEN 1 AND 5)` 在数据库层兜底评分范围。

| 方法 | 路径 | 权限 | 说明 |
|---|---|---|---|
| `GET` | `/api/v1/books/{book_id}/reviews` | 公开 | 某本书的评价列表，按时间倒序分页 |
| `POST` | `/api/v1/books/{book_id}/reviews` | 登录用户 | 发表评价 `{ "rating": 1~5, "content": "..." }`，返回 201 |
| `PUT` | `/api/v1/reviews/{id}` | 作者本人 / 管理员 | 修改评分或内容（都可选，只传要改的字段） |
| `DELETE` | `/api/v1/reviews/{id}` | 作者本人 / 管理员 | 删除评价，返回 204 |

规则与错误码：

| 规则 | 状态码 | 错误码 |
|---|---|---|
| `rating` 必须在 1~5，`content` 最多 2000 字 | 400 | `VALIDATION_ERROR` |
| 同一用户对同一本书重复评价 | 409 | `ALREADY_REVIEWED` |
| 图书不存在 | 404 | `NOT_FOUND` |
| 修改 / 删除他人的评价（管理员除外） | 403 | `FORBIDDEN` |

`ReviewResponse` 通过 `REVIEW_VIEW_SELECT` 关联 `books`、`users`，一次带回 `book_title` 和 `username`，前端展示列表不需要二次查询。内容在写入前 `trim()`，纯空格内容会存成空串（“只打分不写字”是合理场景）。

---

## 17.2 评分聚合：冗余列 + 事务内增量

第 15 章的 `BookResponse` 里已经有 `rating_avg` 和 `rating_count`，来源是 `books` 表上的两个冗余列：

```sql
rating_sum   INTEGER NOT NULL DEFAULT 0,
rating_count INTEGER NOT NULL DEFAULT 0
```

第 15 章查询时用 `CASE WHEN rating_count > 0 THEN rating_sum::float8 / rating_count ELSE 0 END` 得到均值，排序 `sort=rating_desc` 也直接按 `rating_avg` 排。评论模块的职责就是**在评价增删改的同一个事务里同步维护这两列**：

| 操作 | `rating_sum` 变化 | `rating_count` 变化 |
|---|---|---|
| 新建评分 `r` | `+r` | `+1` |
| 修改评分 `old → new` | `+(new - old)`，不变则不动 | `0` |
| 删除评分 `r` | `-r` | `-1` |

核心 SQL 只有一句：

```sql
UPDATE books SET rating_sum = rating_sum + $2, rating_count = rating_count + $3,
                 updated_at = now()
WHERE id = $1
```

为什么用**增量**而不是“查出所有评价重新算 AVG 再写回”？因为后者在并发下会丢更新：两个事务同时读到旧均值、各自加 1 再写回，结果只加了 1。而 `SET rating_sum = rating_sum + $delta` 是数据库在行锁保护下原子完成的，天然并发安全；再配合 `reviews` 写入与聚合更新同事务，任何一步失败都整体回滚，不会出现“评价存在但计数没加”的漂移。

创建评价的 service 主干：

```rust
let mut tx = state.db.begin().await?;
let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM books WHERE id = $1)")
    .bind(book_id)
    .fetch_one(&mut *tx)
    .await?;
if !exists {
    return Err(AppError::NotFound(format!("图书 {book_id} 不存在")));
}

let review_id = Uuid::now_v7();
if let Err(err) = repo::insert(&mut tx, review_id, book_id, auth.id, payload.rating, &content).await {
    return Err(map_review_error(err));
}
repo::adjust_book_rating(&mut tx, book_id, i32::from(payload.rating), 1).await?;
tx.commit().await?;
```

`map_review_error` 把唯一冲突 `23505` 翻译成 409 `ALREADY_REVIEWED`——同样是“数据库唯一约束兜底 + 应用层翻译”。

修改评价时先 `SELECT * FROM reviews WHERE id = $1 FOR UPDATE` 锁住评价行，校验本人或管理员后更新，只有评分发生变化才执行聚合调整：

```rust
let delta = i32::from(new_rating) - i32::from(review.rating);
if delta != 0 {
    repo::adjust_book_rating(&mut tx, review.book_id, delta, 0).await?;
}
```

删除则同步减去 `-rating` 和 `-1`。注意 `rating` 在表里是 `SMALLINT`（`i16`），而聚合列是 `INTEGER`（`i32`），所以用 `i32::from(...)` 做拓宽；$\delta$ 可正可负，SQL 里 `+ $2` 一个写法覆盖三种操作。

---

## 17.3 预约排队：状态机与接口

当一本书的所有副本都被借走时，读者可以预约排队。`reservations` 表的状态机：

```text
            入队               有副本归还/取消释放名额
  (无) ──────────► waiting ──────────────────────────► ready ──── 借书成功 ──► fulfilled
                     │                                  │
                     │ 本人/管理员取消                    ├── 本人/管理员取消 ──► cancelled
                     └──────────────► cancelled ◄───────┘
                                                        └── 超过取书期限 ──────► expired
```

- `waiting`：排队中，按 `(created_at, id)` 先来先得；
- `ready`：已有可借副本为其预留，`ready_at` 记录分配时间，`expires_at = ready_at + reservation_hold_days`（默认 3 天）；
- `fulfilled`：预约人成功借到书（借 ready 或排队中因出现富余副本直接借走都算）；
- `cancelled`：预约人主动取消或管理员取消；
- `expired`：超过取书期限未取。

**接口一览**：

| 方法 | 路径 | 权限 | 说明 |
|---|---|---|---|
| `POST` | `/api/v1/reservations` | 登录用户 | 预约 `{ "book_id": "..." }`，返回 201 |
| `POST` | `/api/v1/reservations/{id}/cancel` | 本人 / 管理员 | 取消进行中的预约 |
| `GET` | `/api/v1/users/me/reservations` | 登录用户 | 我的预约（`status`/`book_id`/分页） |
| `GET` | `/api/v1/reservations` | 管理员 | 全部预约（`status`/`book_id`/`user_id`/分页） |

**入队规则**（`reservations::service::create`，全程持有图书级咨询锁）：

| 规则 | 状态码 | 错误码 |
|---|---|---|
| 图书必须存在 | 404 | `NOT_FOUND` |
| 当前正在借阅这本书 | 409 | `ALREADY_BORROWED` |
| 已有进行中的预约（`waiting` 或 `ready`） | 409 | `ALREADY_RESERVED` |
| 当前存在“未被待取预约认领”的可借副本 | 409 | `COPIES_AVAILABLE` |

“有可借副本就别排队，直接借”的提示由这一对计数决定：

```rust
let available = repo::count_available_copies(&mut tx, book_id).await?;
let active_ready = repo::count_active_ready(&mut tx, book_id).await?;
if available > active_ready {
    return Err(AppError::conflict("COPIES_AVAILABLE", "当前有可借副本，请直接借阅，无需预约"));
}
```

`count_active_ready` 只统计**未过期**的 `ready` 预约（`expires_at > now()`）：每个尚未过期的待取预约都“认领”了一个可借副本。这个不变量（`active_ready <= available`）是后面所有联动逻辑的基石。

**排队位置**在视图查询里实时计算，不需要存储：

```sql
CASE WHEN r.status = 'waiting' THEN (
    SELECT count(*) + 1 FROM reservations r2
    WHERE r2.book_id = r.book_id AND r2.status = 'waiting'
      AND (r2.created_at, r2.id) < (r.created_at, r.id)
) ELSE NULL END AS queue_position
```

PostgreSQL 的行比较 `(a, b) < (c, d)` 按字典序比较元组：排在我之前（更早创建，或时间相同但 id 更小）的等待者数量 + 1 就是我的位置。只用 `created_at` 排序是不够的——同一事务时间戳可能相同，加 `id`（UUID v7 随时间递增）保证次序严格且稳定。非 `waiting` 状态返回 `NULL`，对应 `Option<i64>`。

**取消规则**（`reservations::service::cancel`）：只有本人或管理员可以取消；只有 `waiting` / `ready` 状态可取消，其余状态返回 409 `INVALID_RESERVATION_STATUS`。

---

## 17.4 核心：借阅与预约的联动

这一节把第 16 章的三条借阅路径重新打开，看看预约加入后它们各自多了什么。

### 17.4.1 还书：把待取名额分配给队首

`loans::service::return_loan` 在归还借阅、释放副本之后：

```rust
repo::lock_book(&mut tx, loan.book_id).await?;
let _ = reservations_service::promote_next_waiting(
    &mut tx,
    loan.book_id,
    loan_cfg.reservation_hold_days,
)
.await?;
```

`promote_next_waiting` 定义在预约模块，被还书和取消预约复用：

```rust
pub async fn promote_next_waiting(
    conn: &mut PgConnection,
    book_id: Uuid,
    hold_days: i64,
) -> Result<Option<Uuid>, sqlx::Error> {
    let available = repo::count_available_copies(&mut *conn, book_id).await?;
    let active_ready = repo::count_active_ready(&mut *conn, book_id).await?;
    if available <= active_ready {
        return Ok(None);
    }
    let Some(next) = repo::next_waiting_for_update(&mut *conn, book_id).await? else {
        return Ok(None);
    };
    repo::promote_ready(&mut *conn, next.id, hold_days).await?;
    Ok(Some(next.id))
}
```

- 只有“可借副本数 > 未过期 ready 预约数”时才有富余名额可分配，否则直接返回；
- 队首查询 `ORDER BY created_at, id LIMIT 1 FOR UPDATE`；
- `promote_ready` 用数据库时钟设置 `ready_at = now()`、`expires_at = now() + make_interval(days => hold_days)`；
- **调用方必须已经持有图书级咨询锁**——函数签名不强制，但这是约定，注释与本章都强调这一点。同一本书的两笔还书并发时，图书锁保证它们串行地“释放副本 → 分配名额”。

注意 `promote_next_waiting` 每次只提升一个等待者；一次还书只释放一个副本，正好分配一个名额。如果管理员一次性修复了多个副本，这个函数不会被触发，等待者需要等下一次借还（或第 23 章的定时任务补扫）——这是本章实现的简化边界。

### 17.4.2 借书：预约优先权与履约

`borrow_book` 在第 16 章的规则检查之后、选副本之前插入了一段预约逻辑（仍在图书级咨询锁保护下）：

```rust
// 5. 预约优先权：先在图书锁下清理过期的待取预约，再判断副本是否被预约预留
reservations_repo::expire_overdue_ready(&mut tx, payload.book_id).await?;
let own_ready =
    reservations_repo::find_ready_for_user_for_update(&mut tx, payload.book_id, user_id).await?;
if own_ready.is_none() {
    let available = reservations_repo::count_available_copies(&mut tx, payload.book_id).await?;
    let active_ready = reservations_repo::count_active_ready(&mut tx, payload.book_id).await?;
    if active_ready > 0 && available <= active_ready {
        return Err(AppError::conflict("BOOK_RESERVED", "该书的可借副本已被预约读者预留，请预约排队"));
    }
}
```

随后在借阅记录插入成功后：

```rust
// 借到书即视为预约目标已达成：把该用户在该书上的 waiting / ready 预约标记为 fulfilled
reservations_repo::fulfill_open_reservations(&mut tx, payload.book_id, user_id).await?;
```

这里有四个设计点：

1. **惰性过期清理**：先把过期未取的 `ready` 预约标记为 `expired`。这样即使第 23 章的后台清理任务还没来得及跑，过期名额也不会再阻塞其他读者，而且清理与后续判断在同一事务、同一图书锁下，不会出现中间态。
2. **持有人通路**：`find_ready_for_user_for_update` 找到当前用户自己的 `ready` 预约（同时加行锁），`own_ready.is_some()` 时跳过“副本是否被预留”的检查，直接进入选副本流程。
3. **非持有人拦路**：`available <= active_ready` 说明每个可用副本都被待取预约认领了，返回 409 `BOOK_RESERVED`。如果有 3 个副本、只有 1 个 `ready` 预约，那么 `available=3 > active_ready=1`，其他读者仍然可以借走剩余 2 个——多人预约多副本的场景是自洽的。
4. **履约收尾**：借书成功后把该用户在该书上的 `waiting` / `ready` 预约统一置为 `fulfilled`。这同时覆盖了另一种情况：某读者本来在 `waiting`，后来因为名额过期/取消产生了富余副本，他直接借走了书——排队目标已经达成，残留的 `waiting` 记录如果不处理，将来还书时还会把他自己的预约提升成 `ready`，造成自锁。

### 17.4.3 续借：有人排队就拒绝

`renew_loan` 在次数检查之后、延长到期时间之前：

```rust
// 有读者排队或待取时不允许续借（先锁图书，与借书/还书的锁顺序一致）
repo::lock_book(&mut tx, loan.book_id).await?;
if reservations_repo::has_blocking_reservations(&mut tx, loan.book_id).await? {
    return Err(AppError::conflict("RESERVATION_EXISTS", "该书有其他读者预约，不能续借"));
}
```

`has_blocking_reservations` 把“排队中”以及“尚未过期的待取”都算作阻塞项；已过期的 `ready` 不算——不需要先执行清理更新，查询里用 `expires_at > now()` 过滤即可。这样预约队列的公平性得到保证：你不能一边有人排队，一边无限续借占着书。

### 17.4.4 取消预约：释放名额并顺延

`reservations::service::cancel` 的关键步骤：

```rust
// 先拿图书锁、再锁预约行：与借书/还书/入队保持全局一致的锁顺序。
// 不加锁的 book_id 预读只用于确定锁键，随后会在行锁下重新读取完整记录。
let Some(book_id) = repo::find_book_id(&mut tx, reservation_id).await? else {
    return Err(AppError::NotFound(format!("预约 {reservation_id} 不存在")));
};
crate::modules::loans::repo::lock_book(&mut tx, book_id).await?;
let Some(reservation) = repo::find_for_update(&mut tx, reservation_id).await? else { ... };
// 权限、状态检查 ...
repo::cancel(&mut tx, reservation_id).await?;
if reservation.status == "ready" {
    // 取消了一个待取名额：如果还有“未被认领”的可借副本，顺延给队首等待者
    let _ = promote_next_waiting(&mut tx, book_id, hold_days).await?;
}
```

注意这里的锁顺序细节：如果先 `find_for_update` 锁预约行、再去拿图书锁，会与“借书（图书锁 → 锁自己的 ready 预约行）”形成环，同一用户并发“取消 ready 预约 + 借书”就可能死锁。因此先用一次不加锁的 `SELECT book_id` 确定锁键（`find_book_id`），**先锁图书、再锁预约行**，与借书、还书路径保持一致。只有取消的是 `ready` 状态时才需要顺延——取消 `waiting` 只是队伍变短，不影响副本分配；取消 `ready` 则意味着有一个“已认领副本”的名额被释放，`promote_next_waiting` 会发现 `available > active_ready`，把队首 `waiting` 提升为 `ready`。

### 17.4.5 全局锁顺序

把第 16、17 章所有加锁路径放在一张表里（`→` 表示持有前者后再申请后者）：

| 操作 | 加锁顺序 |
|---|---|
| 借书 | 用户咨询锁 → 图书咨询锁 → 副本行锁（`SKIP LOCKED`）/ 当前用户的 ready 预约行锁 |
| 入队预约 | 图书咨询锁 |
| 取消预约 | 图书咨询锁 → 预约行锁 |
| 还书 | 借阅行锁 → 图书咨询锁 → 队首 waiting 预约行锁 |
| 续借 | 借阅行锁 → 图书咨询锁 →（只读检查预约） |

没有任何一条路径在持有“图书锁/预约行锁”之后再回头申请“借阅行锁”或“用户锁”；借书与续借/还书之间也没有共享同一行的可能（借书只插入新借阅行，不锁已有借阅行）。因此不会形成等待环。这个“画锁依赖图”的习惯，在多模块共享同一批表时非常值得保留。

---

## 17.5 测试：五个场景

新增两个测试文件，全部由 `#[sqlx::test]` 提供干净数据库。

**`tests/reviews.rs`**

- `review_crud_updates_book_rating`：alice 打 5 分（内容空白被裁剪）→ 图书 `rating_avg=5.0, rating_count=1`；重复评价 409 `ALREADY_REVIEWED`；bob 打 3 分 → 均值 4.0；公开列表最新在前（bob 第一、alice 第二）；alice 改 1 分（不传 content 时内容保持不变）→ 均值 2.0；bob 改 alice 的评价 403；alice 删除 → 均值 3.0；重复删除 404；alice 删 bob 的评价 403，管理员删除成功 → 均值归零 `0.0`、计数归 `0`。
- `review_validation_and_permissions`：未登录 401 `MISSING_TOKEN`；评分 0 和 6 都 400 `VALIDATION_ERROR`；内容 2001 字 400；图书不存在时创建和列表都 404；不存在的评价 404。

**`tests/reservations.rs`**

- `reservation_queue_and_return_allocation`：唯一副本被 alice 借走 → bob、carol 排队，`queue_position` 分别为 1、2；重复预约 409 `ALREADY_RESERVED`；正在借阅者预约 409 `ALREADY_BORROWED`；**alice 续借被 409 `RESERVATION_EXISTS` 拒绝**；alice 还书 → bob 变 `ready`，`expires_at - ready_at` 恰好 3 天；carol 借书被 409 `BOOK_RESERVED` 拒绝；bob 借书成功且预约为 `fulfilled`；bob 还书 → carol 顺延为 `ready`，carol 借书归还，副本回到可借池。
- `reservation_cancel_rules_and_promotion`：有可借副本时预约 409 `COPIES_AVAILABLE`；不存在的图书 404；未登录 401；bob 不能取消 carol 的预约（403）；carol 取消 `waiting` 后位置 3→2 的 dave 前进一位；取消 `ready`（bob）后 dave 立刻被顺延为 `ready`；重复取消失败 409 `INVALID_RESERVATION_STATUS`；管理员可取消他人预约；管理员队列过滤与非法 `status` 400；普通用户访问管理员队列 403。
- `expired_ready_reservation_can_be_reclaimed`：bob 的 `ready` 预约被手动改成 1 小时前过期 → 排队中的 carol 直接借书成功（借书时的惰性清理把 bob 标记为 `expired`，同时 carol 的 `waiting` 因借到书变为 `fulfilled`）；bob 再借书得到 409 `NO_AVAILABLE_COPY`（过期预约不再有优先权）；carol 归还后副本可借。

加上第 16 章的 6 个借阅测试仍然全部通过，`cargo test -p bookhub` 共 10 个测试二进制全部绿灯。

---

## 17.6 C++ 对照

| 概念 | C++ 做法 | Rust / Axum + SQLx 做法 |
|---|---|---|
| 状态机 | `enum class ReservationStatus` + 一堆 `switch`，状态存数据库时常退化成魔法数字 | `status VARCHAR + CHECK` 约束状态集合；业务校验在 service，数据库约束兜底 |
| 排队与唤醒 | `std::condition_variable` + 队列，进程退出/多实例就失效 | 队列表 + 数据库行锁/咨询锁；还书事务内直接“催生”下一个 `ready`，等价于把唤醒持久化 |
| 聚合计数 | 读写锁保护内存计数器，或定时全量重算 | 明细表和聚合列同事务更新，用增量 SQL 原子累加，无锁无漂移 |
| 锁顺序 | `std::scoped_lock(m1, m2)` 编译期防死锁；手写 `lock()` 顺序错了线上才暴露 | 数据库锁没有编译期检查，必须靠文档约定 + Code Review + “先锁图书再锁预约行”的固定顺序 |
| 谁认领了资源 | 需要额外字段 `reserved_copy_id` 或内存映射 | 用不变量 `active_ready <= available` 隐式表达“每个待取预约认领一个可借副本”，无需绑定具体副本 |

---

## 17.7 常见坑

1. **用“查 AVG 再写回”维护评分**：并发丢更新。正确做法是同事务内 `rating_sum = rating_sum + delta`；如果需要校准，可以另写离线任务 `UPDATE books SET rating_sum = ..., rating_count = ... FROM (SELECT ... FROM reviews GROUP BY book_id)`。
2. **更新评分却忘记改计数**：修改评分时 `count_delta` 必须是 0（数量没变），删除时 `sum_delta = -rating, count_delta = -1`——三个操作的增量表最好写在注释或文档里。
3. **排队排序只用 `created_at`**：同一事务时间戳相同会得到不确定顺序；用 `(created_at, id)` 元组比较，`queue_position` 计算和 `next_waiting_for_update` 的 `ORDER BY` 必须一致。
4. **只靠后台任务处理过期 `ready`**：任务有间隔窗口，期间过期预约仍会以 `BOOK_RESERVED` 拦住其他读者。在借书/入队事务里做一次惰性清理，后台任务（第 23 章）只是补扫，不承担唯一职责。
5. **取消 `ready` 预约忘记顺延**：名额悬空，队首等待者明明有书可借却仍是 `waiting`。`final status == "ready"` 时调用 `promote_next_waiting`。
6. **借书后不清理该用户的 `waiting` 预约**：用户已经借到书，残留的排队记录日后被提升为 `ready`，而副本不足时会把自己或别人卡住。借书事务里无条件执行 `fulfill_open_reservations`。
7. **取消预约的锁顺序反了**：先锁预约行再抢图书锁，与借书路径形成死锁。先无锁读 `book_id` 确定锁键，再按“图书 → 预约行”加锁。
8. **在没持有图书锁的地方调用 `promote_next_waiting`**：两个并发调用可能同时看到“有富余名额”而重复提升。函数注释写明前置条件，调用方（还书、取消）都必须已持有 `lock_book`。
9. **`SMALLINT` 与 `INTEGER` 混用**：`rating` 是 `i16`，聚合列是 `i32`，Rust 侧不要图省事全都用 `i64`（第 16 章的 SQLx 严格类型检查会给颜色看）。
10. **`queue_position` 序列化**：`Option<i64>` 在 JSON 里是 `null`，测试里用 `.is_null()` 断言；不要自作主张序列化成字符串或 0。

---

## 17.8 小结与练习

本章补齐了 BookHub 的读者互动与借阅公平性：

- 评论模块：每人每书一条评价，评分 1~5，创建/修改/删除都在事务内用增量维护 `books.rating_sum / rating_count`，`CHECK` 约束与唯一约束在数据库层兜底；
- 预约模块：无可借副本时入队，`(created_at, id)` 先来先得，`queue_position` 实时计算；`ready` 预约通过“认领一个可借副本”（`active_ready <= available`）表达优先权；
- 借阅联动：还书时分配名额、借书时校验预约优先权并履约、续借被排队阻塞、取消 `ready` 时顺延名额；过期 `ready` 在借书/入队路径惰性清理，为第 23 章后台任务留好了接口；
- 锁顺序：借书「用户 → 图书 → 副本/预约」、预约操作「图书 → 预约」、还书/续借「借阅 → 图书 → 预约」，全局无环。

**练习**

1. 给评论列表加 `sort=rating_desc`（高分在前）与 `rating` 过滤（只看 4~5 星），复用第 15 章 `QueryBuilder` 的白名单思路。
2. 在管理员队列接口上增加 `GET /api/v1/admin/reservations/{id}` 单条详情，并让普通用户只能查看自己的预约。
3. 实现“批量释放”：管理员把某副本从 `repair` 改回 `available` 时，如果该书有 `waiting` 预约，也触发一次 `promote_next_waiting`（注意补上图书锁）。
4. 写一个并发测试：一本书只有 1 个副本，10 个读者并发预约（先让副本被借走），断言恰好 10 条 `waiting` 记录且 `queue_position` 是 1~10 的一个排列。
5. 思考题：假设有 2 个副本、3 个待取 `ready` 预约（不变量被管理员把其中一个副本改成 `lost` 打破），此时持有人借书会发生什么？请构造测试验证行为，并思考是否需要管理员操作时自动修复预约。
6. 为评论写一个“评分聚合自愈”函数：对指定图书根据 `reviews` 明细重算 `rating_sum / rating_count`，并在单元测试里验证增量维护与全量重算的结果一致。

下一章进入生产级能力：用 Redis 给图书详情与热门榜单加速，同时处理缓存穿透、击穿与雪崩。
