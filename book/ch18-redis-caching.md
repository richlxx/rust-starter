# 第 18 章 Redis 缓存实战：详情、热榜与三大经典问题

> **本章目标**
>
> - 用 Cache-Aside 模式给图书详情与热门榜单加速，并设计清晰的 Redis key 规范
> - 处理缓存穿透（负缓存）、缓存击穿（`SET NX PX` 重建锁 + 降级）、缓存雪崩（TTL 抖动）
> - 掌握写路径的缓存失效时机与需要失效的联动字段（副本数、评分、封面等）
> - Redis 故障时优雅降级到数据库，不让缓存成为新的单点
> - 用真实 Redis 写集成测试，验证缓存命中、失效、负缓存与并发冷启动

本章对应代码：`code/bookhub/src/cache.rs`、`modules/books/service.rs`、各写路径的失效调用、`tests/cache.rs`（tag `ch18`）。

---

## 18.1 缓存什么：先做减法

BookHub 已经运行在真实 PostgreSQL 上，但有两类读请求会反复打库：

1. **图书详情 `GET /api/v1/books/{id}`**：用户点进详情页、借书前查看、封面展示都会请求它，典型的读多写少；而 `BookResponse` 由多表 JOIN + 聚合子查询计算（作者名、分类名、评分均值、可借副本数）。
2. **热门榜单 `GET /api/v1/books/hot`**：按近 30 天借阅次数排序，需要对 `loans` 做统计，成本比分页列表更高；而榜单秒级延迟完全可接受。

反过来，**图书列表/搜索不建议做缓存**：关键字、作者、分类、排序、分页组合爆炸，命中率低且失效困难。缓存不是“给所有接口包一层”，而是先识别读多写少、键空间收敛的访问模式。

| 缓存对象 | Key | TTL | 失效方式 |
|---|---|---|---|
| 图书详情 | `bookhub:book:{id}:detail` | 300 秒 + 0~60 秒抖动 | 写路径主动删除 |
| 图书不存在（负缓存） | 同上，值为 `null` | 60 秒 | 自然过期 |
| 热门榜单 | `bookhub:books:hot:{limit}` | 300 秒 + 0~60 秒抖动 | 自然过期（允许滞后） |
| 详情重建锁 | `bookhub:lock:book:{id}:detail` | 3 秒（`PX`） | 回填后删除 |

**Key 命名约定**：统一 `bookhub:` 前缀，`业务:对象:标识:维度` 分层，不把用户输入直接拼进 key（这里的 `id` 是 UUID、`limit` 是归一化后的整数，都在白名单范围内）。

**为什么要 TTL 抖动？** 如果一批图书详情都在同一秒被预热，且 TTL 都是整 300 秒，那么 5 分钟后它们会在同一秒集中过期，数据库瞬间承受全部回源流量——这就是**缓存雪崩**。在 TTL 上叠加一个随机抖动（0~60 秒）可以把过期时间打散：

```rust
/// 给 TTL 叠加 0..=jitter 秒的伪随机抖动。
pub fn jittered_ttl(base_secs: u64, jitter_secs: u64) -> u64 {
    if jitter_secs == 0 {
        return base_secs;
    }
    let byte = Uuid::new_v4().as_bytes()[0];
    base_secs + u64::from(byte) % (jitter_secs + 1)
}
```

不想为一个小抖动引入 `rand` 依赖，用 UUID v4 的一个随机字节足够；单元测试验证 100 次采样都落在 `300..=360`。

---

## 18.2 Cache-Aside 读路径：代码逐段拆解

`modules/books/service.rs` 的 `get` 就是完整的 Cache-Aside（旁路缓存）流程：**先读缓存，未命中再读数据库并回填**。为了同时处理三大问题，它比教科书版本多了三件事。

### 第一步：读缓存，区分三种结果

```rust
match cache::get(&state.redis, &key).await {
    Ok(Some(raw)) => match serde_json::from_str::<Option<BookResponse>>(&raw) {
        Ok(Some(book)) => return Ok(book),
        Ok(None) => return Err(AppError::NotFound(format!("图书 {id} 不存在"))),
        Err(err) => {
            tracing::warn!(error = ?err, book_id = %id, "图书缓存反序列化失败，回源数据库");
        }
    },
    Ok(None) => {}
    Err(err) => tracing::warn!(error = ?err, book_id = %id, "读取图书缓存失败，降级查库"),
}
```

注意 `Option<BookResponse>` 的妙用：

- Redis 里**没有这个 key** → `cache::get` 返回 `Ok(None)`；
- Redis 里有值 `"null"`（负缓存标记）→ 反序列化得到 `Ok(None)` → 直接返回 404；
- Redis 里有正常 JSON → `Ok(Some(book))`。

一个类型就区分了“缓存未命中”和“缓存里明确记录了不存在”。反序列化失败（比如旧版本结构变更）只记 warn 并回源，不会把脏缓存当永久错误。`BookResponse` 为此补上了 `#[derive(Deserialize)]`。

### 第二步：用 `SET NX PX` 抢重建锁（防击穿）

缓存过期的一瞬间，如果热点 key 同时涌进 1000 个请求，它们全部未命中并同时查库回填——数据库被打穿，这就是**缓存击穿**。解决思路是**单飞（singleflight）**：同一时刻只放一个请求回源重建，其余请求等它填好缓存后直接读缓存。

```rust
let lock_key = cache::book_detail_lock_key(id);
let lock_token = Uuid::new_v4().simple().to_string();
let acquired =
    cache::set_nx_px(&state.redis, &lock_key, &lock_token, cache::CACHE_LOCK_TTL_MS)
        .await
        .unwrap_or(false);

if !acquired {
    // 其他请求正在重建：短暂等待后重读缓存，最多 3 次
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(40)).await;
        if let Ok(Some(raw)) = cache::get(&state.redis, &key).await {
            match serde_json::from_str::<Option<BookResponse>>(&raw) {
                Ok(Some(book)) => return Ok(book),
                Ok(None) => return Err(AppError::NotFound(format!("图书 {id} 不存在"))),
                Err(_) => break,
            }
        }
    }
    // 仍未等到：直接查库降级返回，不回填缓存（避免惊群写放大）
    return repo::find_view(&state.db, id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("图书 {id} 不存在")));
}
```

`set_nx_px` 封装的是单条原子命令：

```rust
pub async fn set_nx_px(
    redis: &ConnectionManager,
    key: &str,
    value: &str,
    ttl_ms: u64,
) -> Result<bool, redis::RedisError> {
    let mut conn = redis.clone();
    let result: Option<String> = redis::cmd("SET")
        .arg(key)
        .arg(value)
        .arg("NX")
        .arg("PX")
        .arg(ttl_ms)
        .query_async(&mut conn)
        .await?;
    Ok(result.is_some())
}
```

为什么不用 `SETNX` + `EXPIRE` 两条命令？因为两步之间如果进程崩溃，锁 key 会永不过期，之后所有请求都拿不到锁（一直降级查库）。`SET key val NX PX 3000` 一条命令同时保证“不存在才设置”和“过期自动释放”，持有者崩溃最多锁 3 秒。`value` 存了一个随机 token，为将来用 Lua 做“校验 token 再删除”留好接口（本章简化为直接 `DEL`，极端的“回源超过 3 秒锁已过期被他人获取，自己再 DEL 误删别人锁”的场景在书末讨论）。

没抢到锁的请求：等 3 轮 × 40ms 重读缓存；通常重建只需几毫秒，第一轮就能读到。3 轮后还没等到，直接查库返回但**不回填缓存**，避免失败时几十个请求一起写缓存。

### 第三步：回源、回填、释放锁

```rust
let book = repo::find_view(&state.db, id).await;
if let Ok(found) = &book {
    let fill = match found {
        Some(book) => match serde_json::to_string(&Some(book)) {
            Ok(raw) => cache::set_ex(&state.redis, &key, &raw,
                cache::jittered_ttl(cache::BOOK_DETAIL_TTL_SECS, cache::BOOK_DETAIL_TTL_JITTER_SECS)).await,
            Err(err) => { tracing::warn!(...); Ok(()) }
        },
        None => cache::set_ex(&state.redis, &key, cache::MISSING_MARKER, cache::BOOK_MISSING_TTL_SECS).await,
    };
    if let Err(err) = fill {
        tracing::warn!(error = ?err, book_id = %id, "回填图书缓存失败");
    }
}
if let Err(err) = cache::del(&state.redis, &lock_key).await {
    tracing::warn!(error = ?err, book_id = %id, "释放图书缓存重建锁失败");
}
book?.ok_or_else(|| AppError::NotFound(format!("图书 {id} 不存在")))
```

几个细节：

- 查库结果先绑定到 `book` 而不是直接用 `?`，这样**即使查库失败也会释放重建锁**，其他请求不必等满 3 秒；
- 找到图书 → 正缓存 `Some(book)` 序列化后写入，TTL 带抖动；
- 图书不存在 → 写入 `"null"` 负缓存（`MISSING_MARKER`），TTL 仅 60 秒（**防穿透**：恶意请求随机不存在的 UUID 时，第二次起直接由 Redis 返回 404，不会反复打库；60 秒也不会让新上架的书长时间 404）；
- 序列化 / Redis 写入失败都只记 warn，不影响此次响应——**缓存是加速器，不是正确性依赖**。

### Redis 故障时的降级

回顾上面的代码：`cache::get` 出错 → warn 并继续；`set_nx_px` 出错 → `unwrap_or(false)`（按未抢到锁处理）；等待重读时 `get` 出错会耗尽 3 轮 → 最后走“直查数据库”分支。也就是说 **Redis 整个挂掉时，详情接口只是变慢（每次都查库），不会报错**。这是缓存系统最重要的属性之一：缓存必须是可失效、可绕过的旁路。

---

## 18.3 写路径失效：什么时候删、删哪些 key

### 18.3.1 先写库，再删缓存

Cache-Aside 的标准删除策略是 **先更新数据库，再删除缓存**（而不是“先删缓存再写库”或“更新缓存”）：

```rust
// books::service::update
let updated = repo::update(&state.db, id, ...).await.map_err(map_book_error)?;
if !updated {
    return Err(AppError::NotFound(format!("图书 {id} 不存在")));
}
cache::invalidate_book(&state.redis, id).await;
get(state, id).await
```

- 如果先删缓存再写库：删完到写库完成之间，另一个读请求会回源读到旧值并写回缓存，之后数据库更新了，缓存却留着旧值且长期有效；
- 更新数据库后删除缓存，即使并发读在删除前把旧值写回了缓存，这个时间窗口极短（毫秒级），且缓存最多再旧 TTL 秒；工程上还可以用“延迟双删”进一步缩短窗口，但大多数场景“先写库再删缓存 + TTL 兜底”已经足够；
- 删除失败不抛错、只记 warn（`invalidate_book` 内部处理），不能因为 Redis 抖动让一次成功的数据库写入返回 500；残留的旧缓存最迟在 TTL 后自愈。

### 18.3.2 哪些写操作必须失效详情缓存

`BookResponse` 不只是一张 `books` 表的行——它包含 `author_name`、`category_name`、`rating_avg`、`rating_count`、`available_copies`。所以失效点不止图书自己的 CRUD：

| 模块 / 操作 | 影响的字段 | 是否失效详情 | 代码位置 |
|---|---|---|---|
| `books::update` | 书名、ISBN、出版信息、作者、分类 | 是 | `books/service.rs` |
| `books::delete` | 整条记录不存在 | 是 | `books/service.rs` |
| `books::save_cover` | `cover_url` | 是 | `books/service.rs` |
| `copies::create`（入库） | `available_copies` | 是 | `copies/service.rs` |
| `copies::update_status`（维修/丢失/恢复） | `available_copies` | 是 | `copies/service.rs` |
| `loans::borrow_book` | `available_copies` 减 1 | 是 | `loans/service.rs` |
| `loans::return_loan` | `available_copies` 加 1 | 是 | `loans/service.rs` |
| `reviews::create / update / delete` | `rating_avg`、`rating_count` | 是 | `reviews/service.rs` |
| `loans::renew_loan` | 借阅到期时间（不在 `BookResponse` 里） | 否 | — |
| `reservations::*` | 预约队列（不影响 `BookResponse`） | 否 | — |
| 作者/分类改名 | 严格来说也影响 `author_name`/`category_name` | 本章未失效（见练习） | — |

测试 `book_detail_cache_invalidation_and_negative_cache` 用“**直接改数据库不改缓存**”验证了缓存确实在生效（接口仍返回旧标题），再通过 API 更新验证失效后返回新标题——如果漏掉任何一处失效，测试就会暴露。

作者/分类改名影响详情缓存是目前有意留下的缺口：现实项目里要么在 `authors::update` / `categories::update` 中失效相关缓存（需要按作者查图书 id 批量 DEL），要么缩短 TTL 接受短暂不一致。第 25 章性能优化时会再审视。

---

## 18.4 热门榜单：整体 JSON 缓存 + 路由优先级

新增公开接口 `GET /api/v1/books/hot?limit=10`（`limit` 归一化到 1~50，默认 10）。SQL 复用第 15 章的 `BOOK_VIEW_SELECT`，只追加排序：

```sql
SELECT b.id, b.isbn, b.title, ...   -- BOOK_VIEW_SELECT 原样
FROM books b
JOIN authors a ON a.id = b.author_id
LEFT JOIN categories c ON c.id = b.category_id
ORDER BY (SELECT count(*) FROM loans l
          WHERE l.book_id = b.id AND l.borrowed_at > now() - interval '30 days') DESC,
         rating_avg DESC, b.id ASC
LIMIT $1
```

排序键三层：近 30 天借阅次数降序 → 评分均值降序 → `id` 升序（保证热门程度相同时次序确定，测试依赖这一点）。

`books::service::hot` 的缓存策略比详情更简单：**整份榜单作为一个 JSON 数组缓存**，key 为 `bookhub:books:hot:{limit}`，TTL 300 秒 + 60 秒抖动；**借书/还书不主动删榜单**——榜单允许几分钟滞后，若每次借还都删缓存，热点榜单反而几乎永远命中不了。若业务要求实时，也可以在借还后 `DEL`，或者在 Redis 用 `ZSET` 维护实时排行榜（见练习）。

**路由冲突提醒**：`/books/hot` 与 `/books/{id}` 同时存在时，Axum 底层的 `matchit` 会优先匹配静态段 `hot`，不会把 `hot` 当成 UUID 去解析失败：

```rust
.route("/books", get(handler::list).post(handler::create))
// 静态路径 /books/hot 优先于参数路径 /books/{id} 匹配（matchit 的静态优先规则）
.route("/books/hot", get(handler::hot))
.route("/books/{id}", get(handler::get).put(handler::update).delete(handler::delete))
```

不过把静态路由放在参数路由之前仍是个好习惯，读代码时更不容易误会。

---

## 18.5 测试：直接看 Redis 里的 key

`tests/cache.rs` 除了走 HTTP 接口，还直接检查 Redis 状态（`cache::get`、`TTL` 命令）来验证缓存行为：

**`book_detail_cache_invalidation_and_negative_cache`**

1. 创建图书后缓存已被 `get()` 回填，值包含 `"Cached Book"`，TTL 在 1~360 秒之间；
2. 绕过 API 直接 `UPDATE books SET title='DB Only Title'`，`GET /books/{id}` 仍返回 `"Cached Book"`——证明本次读取命中缓存而非数据库；
3. `PUT /books/{id}` 改名后缓存里是 `"Updated Title"`，接口返回新标题；
4. `DELETE /books/{id}` 后缓存 key 被删除；紧接着 `GET` 返回 404，并写入负缓存值 `"null"`，TTL 在 1~60 秒之间；第二次 404 继续命中负缓存。

**`hot_books_orders_by_recent_loans_and_is_cached`**

1. 测试开始前先 `DEL` 掉 `bookhub:books:hot:7`（同一台 Redis 跨测试共享，榜单 key 与图书无关，必须清理避免互相污染）；
2. 创建 `Cold Book` 与 `Hot Book`，借走 `Hot Book`，`GET /books/hot?limit=7` 返回 `["Hot Book", "Cold Book"]`，Redis 中有缓存且 TTL ≤ 360；
3. 再借走 `Cold Book`（两者各 1 次借阅，按 `id` 升序 `Cold Book` 应排第一）：立刻再查热门榜仍是旧的 `["Hot Book", ...]`（缓存未过期，允许滞后）；
4. 手动 `DEL` 缓存后再查，`Cold Book` 排到第一，证明排序规则正确；
5. `limit=999` 被归一化为 50，缓存 key 是 `bookhub:books:hot:50`。

**`concurrent_detail_reads_succeed_and_share_cache`**

先删除详情缓存，再用 `JoinSet` 并发发出 8 个 `GET /books/{id}`：全部返回 200 且标题正确，结束后缓存存在。这里没有直接断言“数据库只被查询一次”（那需要额外埋点），但覆盖了重建锁竞争路径：一个请求抢锁回源，其余等待重读或降级，任何一条分支都不能报错。

---

## 18.6 C++ 对照

| 概念 | C++ 常见做法 | 本章 Rust 实现 |
|---|---|---|
| 缓存客户端 | 同步 hiredis / redis-plus-plus，连接池手动管理 | `redis` crate 的 `ConnectionManager`：内部自动重连、Clone 廉价、可跨任务共享，`let mut conn = redis.clone()` 即可发命令 |
| 分布式互斥 | `SETNX` + `EXPIRE` 两条命令，或 Redlock 算法 | 单条 `SET key val NX PX 3000` 原子获取带过期时间的锁；跨进程/跨实例生效 |
| 线程内单飞 | `std::mutex` + `condition_variable` 等待首个线程重建 | `tokio::time::sleep` 轮询重读缓存 + 超时降级；等待不阻塞工作线程（async 任务挂起而非线程睡眠） |
| 序列化 | 手写结构体 ↔ JSON / protobuf | `serde_json` + 给 `BookResponse` 加 `Deserialize`，`Option<T>` 的原生 `null` 表达顺势做了负缓存 |
| 缓存降级 | try/catch 包住 Redis 异常，失败走 DB | 每个 Redis 调用都只 `warn` 或 `unwrap_or(false)`，失败路径自然落入“直查数据库” |
| RAII 清理 | scope guard 在析构时删除临时 key | 显式 `del` 释放锁，并把“查库失败也要释放锁”写在分支结构里 |

---

## 18.7 常见坑

1. **缓存对象字段漏失效**：`BookResponse` 是跨表视图，副本入库/借还/评论都会改变它。最稳妥的办法是列出“响应字段 → 写入来源”映射表（如 18.3.2），每新增一个写接口就对照一遍。
2. **先删缓存再写库**：并发读会把旧值回填并长期驻留。固定为“先写库、后删缓存”，缓存 TTL 做最终兜底。
3. **删除缓存失败让业务失败**：Redis 抖动不该影响数据库写入的成功响应；记录 warn，靠 TTL 自愈。
4. **`SETNX` 与 `EXPIRE` 分两条命令**：中间崩溃会导致锁永不过期；用 `SET ... NX PX` 一条命令。
5. **重建锁 TTL 太短或忘记释放**：TTL 必须明显大于一次回源耗时（本章 3 秒），且查库异常路径也要释放锁。简化版直接 `DEL` 在“锁超时被他人重获取”时可能误删，生产可改用 Lua 比较 token 后再删。
6. **负缓存 TTL 设太长**：新上架的书或刚恢复的记录会长时间 404；60 秒是折中，且后台新建后不会主动删不存在的负缓存 key（新 id 本来也不会有负缓存）。
7. **用 `KEYS pattern` 批量清理**：阻塞整个 Redis；如需按前缀清理，应使用 `SCAN` 游标循环（如 `SCAN 0 MATCH bookhub:books:hot:* COUNT 100`）。
8. **缓存分页/搜索结果**：key 维度过高、命中率低、失效面大；缓存单个实体或稳定聚合（榜单）更划算。
9. **忘记处理 Redis 整体故障**：`?` 直接返回 500 会让缓存变成单点。读写两端都要有降级路径。
10. **缓存值与结构体版本不兼容**：修改 `BookResponse` 字段后旧缓存反序列化失败；本章代码会 `warn` 并回源覆盖，更规范的做法是 key 里带版本号（`bookhub:v1:book:{id}:detail`）或发布时清缓存。

---

## 18.8 小结与练习

本章给 BookHub 加上了第一层生产级加速：

- `cache.rs` 封装了连接、存取/删除、`SET NX PX` 互斥锁、`jittered_ttl` 与 key 命名规范；
- 图书详情采用完整 Cache-Aside：负缓存 `"null"` 防穿透、重建锁 + 等待重读 + 降级防击穿、TTL 抖动防雪崩、Redis 故障自动降级；
- 写路径统一“先写库、后删缓存”，覆盖图书、封面、副本、借还、评论等所有会改变 `BookResponse` 的操作；
- 热门榜单整体 JSON 缓存（TTL 300+抖动，允许滞后），并验证了 `/books/hot` 静态路由优先于 `/books/{id}`；
- 三个集成测试直接检查 Redis 中的值与 TTL，证明缓存真的在起作用、失效真的发生。

**练习**

1. 作者/分类改名时也失效相关图书详情缓存：在 `authors::update`、`categories::update` 成功后，查出该作者/分类下的图书 id，逐个 `invalidate_book`（或 `SCAN` 匹配删除），并补测试。
2. 实现一个“延迟双删”变体：更新数据库 → 删除缓存 → 通过 `tokio::spawn` 延迟 500ms 再删一次；思考它解决的竞态与引入的问题。
3. 用 Redis `ZSET` 实现实时热门榜：每次借书 `ZINCRBY bookhub:rank:loans 1 <book_id>`，榜单接口 `ZREVRANGE ... WITHSCORES` 再批量取详情；对比与本章定时重算榜单的优缺点。
4. 给缓存 key 加版本前缀（如 `bookhub:v2:...`），并写一个单元测试验证修改结构体字段后旧 key 不会再被读取。
5. 用 `redis::cmd("SCAN")` 封装 `del_by_prefix(redis, prefix)`，写测试验证能按前缀清理多个热门榜 key，同时不会误删其它 key。
6. 思考题：如果把重建锁的 TTL 从 3 秒改成 100 毫秒，会发生什么？请描述请求时序并解释为什么“等待重读缓存”的次数与间隔需要和回源耗时匹配。

下一章把这些 Redis 能力用于横切关注点：滑动窗口限流（Lua 脚本）与管理员操作审计中间件。
