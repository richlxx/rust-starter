# 第 15 章 图书与目录管理

> **本章目标**
>
> - 实现作者、分类、图书三个目录模块的 CRUD 与权限控制
> - 用 `QueryBuilder` 构建动态搜索、过滤、排序与分页（关键字 + 作者 + 分类 + 排序白名单）
> - 用一个“图书视图”查询同时得到作者名、分类名、评分均值与可借副本数
> - 实现封面上传：Multipart 解析、魔数校验、随机文件名、静态文件服务
> - 熟悉 `sqlx 0.9` 的 `SqlSafeStr` 约束与 `serde_urlencoded` 的 `flatten` 陷阱

本章对应代码：`code/bookhub/src/modules/{authors,categories,books}/`、`src/pagination.rs`（tag `ch15`）。

---

## 15.1 三个目录模块与权限

| 模块 | 路径 | 公开接口 | 管理员接口（`AdminUser`） |
|---|---|---|---|
| 作者 | `/api/v1/authors` | `GET` 列表（`?keyword=`）、`GET /{id}` | `POST`、`PUT /{id}`、`DELETE /{id}` |
| 分类 | `/api/v1/categories` | `GET` 列表、`GET /{id}` | `POST`、`PUT /{id}`、`DELETE /{id}` |
| 图书 | `/api/v1/books` | `GET` 列表（搜索/过滤/排序/分页）、`GET /{id}` | `POST`、`PUT /{id}`、`DELETE /{id}`、`POST /{id}/cover` |

三个模块都是标准分层：`model.rs`（行结构）、`dto.rs`（请求校验 + 响应）、`repo.rs`（SQL）、`service.rs`（业务与错误映射）、`handler.rs`（提取器与响应）、`routes.rs`（子路由）。`src/modules/mod.rs` 和 `src/routes.rs` 把它们 `merge` 进 `/api/v1`。

管理员写接口的 handler 只需一个参数：

```rust
pub async fn create(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(payload): Json<CreateAuthorRequest>,
) -> Result<(StatusCode, Json<AuthorResponse>), AppError> {
    let author = service::create(&state.db, payload).await?;
    Ok((StatusCode::CREATED, Json(author.into())))
}
```

`AdminUser` 提取器（第 14 章）负责 401/403。测试 `catalog_crud_search_and_permissions` 固定了：匿名创建 → 401 `MISSING_TOKEN`，普通读者 → 403 `FORBIDDEN`，管理员 → 201。**权限写进函数签名**，少看一眼代码都不会漏掉鉴权。

---

## 15.2 通用分页类型

`src/pagination.rs`：

```rust
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct PageQuery {
    #[serde(default = "default_page")]
    pub page: u32,
    #[serde(default = "default_page_size")]
    pub page_size: u32,
}

impl PageQuery {
    /// 规范化：page 至少为 1，page_size 限制在 1..=50。
    pub fn normalized(&self) -> (u32, u32) {
        (self.page.max(1), self.page_size.clamp(1, 50))
    }

    pub fn offset(&self, page: u32, page_size: u32) -> i64 {
        i64::from(page - 1) * i64::from(page_size)
    }
}

#[derive(Debug, Serialize)]
pub struct PageResponse<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub page: u32,
    pub page_size: u32,
}
```

`page_size` 做上限裁剪（防止 `?page_size=100000` 拖垮数据库），`page` 最小为 1。所有分页接口统一返回 `{ items, total, page, page_size }`（第 20 章会把它写进 API 规范）。

> **踩坑预告**：图书列表的查询结构把 `page`/`page_size` 直接平铺声明，没有用 `#[serde(flatten)]` 复用 `PageQuery`——因为 `axum::extract::Query` 底层的 `serde_urlencoded` 不支持 `flatten`（会导致合法的 `?page=1` 被拒成 400）。本节代码里专门留了注释；这是实际踩中后修掉的问题。

---

## 15.3 图书查询：视图、动态过滤与排序

### BookResponse：一次查询拿全展示字段

列表和详情返回 `BookResponse`（实现 `sqlx::FromRow + Serialize`）：

```rust
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct BookResponse {
    pub id: Uuid,
    pub isbn: Option<String>,
    pub title: String,
    pub author_id: Uuid,
    pub author_name: String,
    pub category_id: Option<Uuid>,
    pub category_name: Option<String>,
    pub publisher: Option<String>,
    pub published_year: Option<i16>,
    pub description: String,
    pub cover_url: Option<String>,
    pub rating_avg: f64,
    pub rating_count: i32,
    pub available_copies: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
```

对应 SQL 视图片段（`repo.rs` 的 `BOOK_VIEW_SELECT`）：

```sql
SELECT b.id, b.isbn, b.title, b.author_id, a.name AS author_name,
       b.category_id, c.name AS category_name, b.publisher, b.published_year,
       b.description, b.cover_url,
       CASE WHEN b.rating_count > 0 THEN b.rating_sum::float8 / b.rating_count ELSE 0 END AS rating_avg,
       b.rating_count,
       (SELECT count(*) FROM book_copies bc WHERE bc.book_id = b.id AND bc.status = 'available') AS available_copies,
       b.created_at, b.updated_at
FROM books b
JOIN authors a ON a.id = b.author_id
LEFT JOIN categories c ON c.id = b.category_id
```

- **JOIN 取名字**，避免先查图书再逐个查作者（N+1 查询）；
- **评分均值**由 `rating_sum / rating_count` 在 SQL 里算出，空评论时为 0（第 17 章维护这两个冗余字段）；
- **可借副本数**用相关子查询统计 `available_copies`（第 16 章往 `book_copies` 入库副本后，这个字段会自动变化）；
- `LEFT JOIN categories` 因为分类可空；`JOIN authors` 因为作者必填。

### 动态过滤：QueryBuilder

搜索条件是可选的：关键字、作者、分类。`QueryBuilder` 的用法：

```rust
fn push_filters(qb: &mut QueryBuilder<Postgres>, query: &BookListQuery) {
    qb.push(" WHERE 1 = 1");
    if let Some(keyword) = query.keyword.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        let pattern = format!("%{keyword}%");
        qb.push(" AND (b.title ILIKE ").push_bind(pattern.clone());
        qb.push(" OR a.name ILIKE ").push_bind(pattern.clone());
        qb.push(" OR COALESCE(b.isbn, '') ILIKE ").push_bind(pattern);
        qb.push(")");
    }
    if let Some(author_id) = query.author_id {
        qb.push(" AND b.author_id = ").push_bind(author_id);
    }
    if let Some(category_id) = query.category_id {
        qb.push(" AND b.category_id = ").push_bind(category_id);
    }
}
```

- **`WHERE 1 = 1`** 是动态拼条件的老技巧，让后续每个条件都以 `AND` 开头，逻辑简单；
- **`push_bind` 永远参数化**，用户输入只作为绑定值，`%` 与 `_` 通配符允许出现在关键字里（如果不想允许，可转义）；
- 总数与列表共用同一个 `push_filters`：`SELECT count(*) FROM books b JOIN authors a ...` 与 `BOOK_VIEW_SELECT` 各自构建一次，保证 `total` 与过滤条件一致；
- **排序字段绝不能来自用户字符串**。`BookSort` 枚举反序列化（`newest` / `title_asc` / `rating_desc`），映射到固定的 SQL 片段：

```rust
fn order_clause(sort: BookSort) -> &'static str {
    match sort {
        BookSort::Newest => " ORDER BY b.created_at DESC, b.id DESC",
        BookSort::TitleAsc => " ORDER BY lower(b.title) ASC, b.id ASC",
        BookSort::RatingDesc => " ORDER BY rating_avg DESC, b.rating_count DESC, b.id ASC",
    }
}
```

每个排序都追加 `b.id` 作为最终 tie-breaker，保证分页稳定（否则相同排序值的行在 `OFFSET` 分页时可能重复或遗漏）。

### sqlx 0.9 的两个 API 细节

1. **`SqlSafeStr`**：sqlx 0.9 给 `query`/`query_as` 加了 SQL 字符串安全约束——只接受 `&'static str`，动态拼接的 `String` 必须显式用 `sqlx::AssertSqlSafe(sql)` 包裹（表示“人工审计过，不含注入”）。例如详情查询是常量前缀加固定 `WHERE b.id = $1`：

```rust
let sql = format!("{BOOK_VIEW_SELECT} WHERE b.id = $1");
sqlx::query_as::<_, BookResponse>(AssertSqlSafe(sql)).bind(id).fetch_optional(pool).await
```

这条约束迫使你停下来想一想：任何进入 SQL 字符串的动态部分是否可能来自用户输入。本书所有动态条件都走 `QueryBuilder::push_bind`，只有这种“常量 + 常量”的拼接收敛在一处。

2. **`QueryBuilder<Postgres>` 不再带生命周期参数**（0.9 改为拥有内部缓冲），如果照抄旧教程的 `QueryBuilder<'_, Postgres>` 会报 `E0107` 生命周期参数数量不匹配。

---

## 15.4 CRUD 与错误映射

创建图书（`service::create`）：

```rust
pub async fn create(state: &AppState, payload: CreateBookRequest) -> Result<BookResponse, AppError> {
    payload.validate()?;
    validate_year(payload.published_year)?;

    let id = Uuid::now_v7();
    let description = payload.description.unwrap_or_default();
    repo::insert(&state.db, NewBook { id, /* ... */ })
        .await
        .map_err(map_book_error)?;
    get(state, id).await
}

fn map_book_error(err: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db_err) = &err {
        if db_err.code().as_deref() == Some("23505") {
            return match db_err.constraint() {
                Some("books_isbn_key") => AppError::conflict("ISBN_TAKEN", "ISBN 已存在"),
                _ => AppError::Database(err),
            };
        }
        if db_err.code().as_deref() == Some("23503") {
            return AppError::bad_request("INVALID_REFERENCE", "作者或分类不存在");
        }
    }
    AppError::Database(err)
}
```

- **`23505`（唯一冲突）**：`isbn` 唯一索引 → 409 `ISBN_TAKEN`；
- **`23503`（外键冲突）**：`author_id` / `category_id` 不存在 → 400 `INVALID_REFERENCE`。不用先查一遍作者是否存在，数据库约束兜底更可靠；
- **`published_year` 校验**放在 `validate_year` 里（1000..=2100），而不是硬塞 validator 注解，错误码 `INVALID_YEAR` 更明确；
- 更新（`PUT /books/{id}`）用 `COALESCE($n, 列)` 实现“传了才改”，并把 7 个可选字段收进 `BookUpdate` 结构体——否则 repo 函数会有 9 个参数，触发 `clippy::too_many_arguments`；
- 删除图书：如果副本已有借阅记录（`loans.copy_id` 外键 RESTRICT），删除会触发 `23503`，`map_book_error` 把它保留为 `Database` → 500 并不合适。`delete` 单独处理：

```rust
pub async fn delete(state: &AppState, id: Uuid) -> Result<(), AppError> {
    match repo::delete(&state.db, id).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(AppError::NotFound(format!("图书 {id} 不存在"))),
        Err(sqlx::Error::Database(db_err)) if db_err.code().as_deref() == Some("23503") => {
            Err(AppError::conflict("BOOK_HAS_LOANS", "该图书存在借阅记录，无法删除"))
        }
        Err(err) => Err(AppError::Database(err)),
    }
}
```

作者的删除同理映射为 409 `AUTHOR_IN_USE`（`books.author_id` 是 RESTRICT）；分类删除时 `books.category_id` 是 `ON DELETE SET NULL`，图书不受影响。测试 `delete_conflicts_when_referenced` 覆盖了这几条规则。

---

## 15.5 封面上传

### Multipart 解析

axum 处理 `multipart/form-data` 需要开启 `multipart` feature（工作区：`axum = { version = "0.8", features = ["multipart"] }`）。handler 只负责取出 `file` 字段的字节：

```rust
pub async fn upload_cover(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
    mut multipart: Multipart,
) -> Result<Json<BookResponse>, AppError> {
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|err| AppError::bad_request("INVALID_MULTIPART", format!("解析上传内容失败: {err}")))?
    {
        if field.name() != Some("file") {
            continue;
        }
        let bytes = field
            .bytes()
            .await
            .map_err(|err| AppError::bad_request("INVALID_MULTIPART", format!("读取上传内容失败: {err}")))?;
        return Ok(Json(service::save_cover(&state, id, &bytes).await?));
    }
    Err(AppError::bad_request("MISSING_FILE", "缺少文件字段 file"))
}
```

### 业务校验与落盘

`service::save_cover` 做四件事：

1. **大小限制**：空文件拒绝；超过 2MB 返回 `FILE_TOO_LARGE`（全局 `DefaultBodyLimit` 设了 2MB，这里再按字段检查一次）；
2. **魔数校验**（不信任文件名与 `Content-Type`）：
   ```rust
   pub fn detect_image_ext(bytes: &[u8]) -> Option<&'static str> {
       if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
           Some("jpg")
       } else if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
           Some("png")
       } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
           Some("webp")
       } else {
           None
       }
   }
   ```
3. **随机文件名**：`{uuid_v7}.{ext}`，扩展名来自魔数判断结果，**不使用用户提供的文件名**，杜绝 `../../etc/passwd` 路径穿越与同名覆盖；
4. **写入并更新 URL**：`uploads/{uuid}.png` → `cover_url = /uploads/{uuid}.png`。上传目录来自配置 `[storage].uploads_dir`。

### 静态文件服务

`src/routes.rs` 用 tower-http 的 `ServeDir`（需要 `fs` feature）：

```rust
.nest_service("/uploads", ServeDir::new(uploads_dir))
```

于是 `GET /uploads/<file>` 直接返回图片。示例：

```bash
curl -X POST http://127.0.0.1:3000/api/v1/books/<id>/cover \
  -H "authorization: Bearer $ADMIN_TOKEN" \
  -F "file=@cover.png"
```

集成测试 `cover_upload_checks_magic_bytes_and_stores_file` 手工构造 multipart 请求：合法 PNG 魔数 → 200 且文件落盘（测试结束清理）；伪装成图片的纯文本 → 400 `UNSUPPORTED_IMAGE`。

---

## 15.6 BookHub 落地与测试

新增 / 修改：

| 文件 | 内容 |
|---|---|
| `src/modules/authors/*` | 作者 CRUD（公开读 + 管理员写） |
| `src/modules/categories/*` | 分类 CRUD（公开读 + 管理员写） |
| `src/modules/books/*` | 图书列表/详情/CRUD/封面上传，`BookResponse` 视图 |
| `src/pagination.rs` | `PageQuery`、`PageResponse<T>` |
| `src/config.rs`、`config/default.toml` | `[storage].uploads_dir` |
| `src/routes.rs` | 合并三个模块、`ServeDir` 服务 `/uploads`、BodyLimit 调至 2MB |
| `tests/books.rs` | 4 个集成测试（CRUD/搜索/分页/权限、错误映射、删除约束、封面上传） |

测试要点：

- 分页：3 本书、`page_size=2` → 第 1 页 2 条、第 2 页 1 条、`total=3`；
- 搜索：`keyword=clean` 命中两本；`category_id=...&sort=title_asc` 顺序正确；
- 权限：匿名 401、普通读者 403、管理员 201；
- 错误映射：无效作者 400 `INVALID_REFERENCE`、重复 ISBN 409 `ISBN_TAKEN`、年份非法 400 `INVALID_YEAR`；
- 删除约束：作者有书 409 `AUTHOR_IN_USE`；删书 204 后再查 404。

---

## 15.7 常见坑

1. **把用户输入拼进 `ORDER BY`**：`format!("ORDER BY {sort}")` 是注入入口。排序/字段名一律用枚举白名单映射到固定字符串。
2. **`Query` + `#[serde(flatten)]`**：`serde_urlencoded` 不支持，合法请求变 400。分页字段直接平铺到查询结构体。
3. **忽略深分页**：`OFFSET 100000` 会扫描并丢弃大量行；数据量大时用 keyset 分页（按 `(created_at, id)` 游标），第 25 章讨论。
4. **信任上传文件名或 Content-Type**：客户端可以伪造。用魔数判断类型、随机文件名、固定目录、绝不把用户字符串拼进路径。
5. **上传目录与代码混放**：`uploads/` 已在 `.gitignore` 中；生产环境应放到挂载卷或对象存储，并在前置代理限制请求体大小。
6. **`sqlx 0.9` 动态 SQL 编译错误**：`SqlSafeStr` 要求 `&'static str`，动态 SQL 用 `AssertSqlSafe` 并确认拼接部分全是常量；新代码优先 `QueryBuilder`。
7. **`clippy::too_many_arguments`**：repo 参数超过 7 个时收成结构体（`NewBook`、`BookUpdate`），可读性也更好。
8. **更新接口用 `COALESCE` 无法把可空字段清空**：传 `null` 与不传无法区分。当前需求不需要“清除分类”；需要时改用 `Option<Option<T>>` + 动态 SET 子句（第 20 章会讨论 PATCH 语义）。
9. **列表接口的 `total` 与 `items` 条件不一致**：共用同一个 `push_filters` 函数；改过滤条件时两处自动同步。

---

## 15.8 小结与练习

**小结**

- 目录模块统一采用 model/dto/repo/service/handler/routes 分层；写操作由 `AdminUser` 提取器守卫。
- `BookResponse` 视图一次查询返回作者名、分类名、评分均值、可借副本数；`QueryBuilder::push_bind` 构建动态过滤；排序白名单枚举映射固定 SQL。
- 唯一冲突 `23505`、外键冲突 `23503` 按约束名映射为业务错误；删除规则由数据库外键策略决定。
- 上传安全三件套：限制大小、魔数校验、随机文件名；`ServeDir` 暴露 `/uploads`。
- `sqlx 0.9`：`QueryBuilder<Postgres>` 无生命周期参数，动态 SQL 需 `AssertSqlSafe`。

**练习**

1. 给图书列表增加 `min_rating` 过滤（`rating_avg >= $n`），注意 `total` 查询也要应用该过滤；写测试验证。
2. 给 `DELETE /books/{id}` 增加“存在未归还借阅时拒绝”的显式检查（当前依赖 `loans.copy_id` 外键 RESTRICT，思考：为什么删除副本会被 `loans` 的 RESTRICT 拦住？`ON DELETE CASCADE` 从 `books` 到 `book_copies` 是否会导致跨表删除时的顺序问题？）。
3. 实现 `DELETE /books/{id}/cover`：删除磁盘上的旧封面文件并将 `cover_url` 置空（提示：需要处理“更新封面时删除旧文件”的孤儿文件问题）。

下一章进入全书的技术核心：借阅流程、事务与并发控制。
