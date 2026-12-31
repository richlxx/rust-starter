//! 图书数据访问：动态过滤用 QueryBuilder，所有用户输入都走 `push_bind`。

use sqlx::postgres::Postgres;
use sqlx::{AssertSqlSafe, PgPool, QueryBuilder};
use uuid::Uuid;

use crate::pagination::PageResponse;

use super::dto::{BookListQuery, BookResponse, BookSort};

const BOOK_VIEW_SELECT: &str = "\
SELECT b.id, b.isbn, b.title, b.author_id, a.name AS author_name, \
       b.category_id, c.name AS category_name, b.publisher, b.published_year, \
       b.description, b.cover_url, \
       CASE WHEN b.rating_count > 0 THEN b.rating_sum::float8 / b.rating_count ELSE 0 END AS rating_avg, \
       b.rating_count, \
       (SELECT count(*) FROM book_copies bc WHERE bc.book_id = b.id AND bc.status = 'available') AS available_copies, \
       b.created_at, b.updated_at \
FROM books b \
JOIN authors a ON a.id = b.author_id \
LEFT JOIN categories c ON c.id = b.category_id";

fn push_filters(qb: &mut QueryBuilder<Postgres>, query: &BookListQuery) {
    qb.push(" WHERE 1 = 1");
    if let Some(keyword) = query
        .keyword
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    {
        let pattern = format!("%{keyword}%");
        qb.push(" AND (b.title ILIKE ").push_bind(pattern.clone());
        qb.push(" OR a.name ILIKE ").push_bind(pattern.clone());
        qb.push(" OR COALESCE(b.isbn, '') ILIKE ")
            .push_bind(pattern);
        qb.push(")");
    }
    if let Some(author_id) = query.author_id {
        qb.push(" AND b.author_id = ").push_bind(author_id);
    }
    if let Some(category_id) = query.category_id {
        qb.push(" AND b.category_id = ").push_bind(category_id);
    }
}

fn order_clause(sort: BookSort) -> &'static str {
    match sort {
        BookSort::Newest => " ORDER BY b.created_at DESC, b.id DESC",
        BookSort::TitleAsc => " ORDER BY lower(b.title) ASC, b.id ASC",
        BookSort::RatingDesc => " ORDER BY rating_avg DESC, b.rating_count DESC, b.id ASC",
    }
}

pub async fn list(
    pool: &PgPool,
    query: &BookListQuery,
) -> Result<PageResponse<BookResponse>, sqlx::Error> {
    let pagination = query.pagination();
    let (page, page_size) = pagination.normalized();

    let mut count_qb: QueryBuilder<Postgres> =
        QueryBuilder::new("SELECT count(*) FROM books b JOIN authors a ON a.id = b.author_id");
    push_filters(&mut count_qb, query);
    let total: i64 = count_qb.build_query_scalar().fetch_one(pool).await?;

    let mut list_qb: QueryBuilder<Postgres> = QueryBuilder::new(BOOK_VIEW_SELECT);
    push_filters(&mut list_qb, query);
    list_qb.push(order_clause(query.sort));
    list_qb.push(" LIMIT ").push_bind(i64::from(page_size));
    list_qb
        .push(" OFFSET ")
        .push_bind(pagination.offset(page, page_size));

    let items: Vec<BookResponse> = list_qb.build_query_as().fetch_all(pool).await?;
    Ok(PageResponse {
        items,
        total,
        page,
        page_size,
    })
}

pub async fn find_view(pool: &PgPool, id: Uuid) -> Result<Option<BookResponse>, sqlx::Error> {
    // 动态字符串只由常量前缀 + 固定 where 组成，不含任何用户输入
    let sql = format!("{BOOK_VIEW_SELECT} WHERE b.id = $1");
    sqlx::query_as::<_, BookResponse>(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// 热门图书：按近 30 天借阅次数降序，其次评分均值与 id（次序稳定）。
pub async fn hot(pool: &PgPool, limit: i64) -> Result<Vec<BookResponse>, sqlx::Error> {
    let sql = format!(
        "{BOOK_VIEW_SELECT} \
         ORDER BY (SELECT count(*) FROM loans l \
                   WHERE l.book_id = b.id AND l.borrowed_at > now() - interval '30 days') DESC, \
                  rating_avg DESC, b.id ASC \
         LIMIT $1"
    );
    sqlx::query_as::<_, BookResponse>(AssertSqlSafe(sql))
        .bind(limit)
        .fetch_all(pool)
        .await
}

pub struct NewBook<'a> {
    pub id: Uuid,
    pub isbn: Option<&'a str>,
    pub title: &'a str,
    pub author_id: Uuid,
    pub category_id: Option<Uuid>,
    pub publisher: Option<&'a str>,
    pub published_year: Option<i16>,
    pub description: &'a str,
}

pub async fn insert(pool: &PgPool, new_book: NewBook<'_>) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO books (id, isbn, title, author_id, category_id, publisher, published_year, description) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id",
    )
    .bind(new_book.id)
    .bind(new_book.isbn)
    .bind(new_book.title)
    .bind(new_book.author_id)
    .bind(new_book.category_id)
    .bind(new_book.publisher)
    .bind(new_book.published_year)
    .bind(new_book.description)
    .fetch_one(pool)
    .await
}

pub struct BookUpdate<'a> {
    pub isbn: Option<&'a str>,
    pub title: Option<&'a str>,
    pub author_id: Option<Uuid>,
    pub category_id: Option<Uuid>,
    pub publisher: Option<&'a str>,
    pub published_year: Option<i16>,
    pub description: Option<&'a str>,
}

pub async fn update(pool: &PgPool, id: Uuid, update: BookUpdate<'_>) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE books SET \
            isbn = COALESCE($2, isbn), \
            title = COALESCE($3, title), \
            author_id = COALESCE($4, author_id), \
            category_id = COALESCE($5, category_id), \
            publisher = COALESCE($6, publisher), \
            published_year = COALESCE($7, published_year), \
            description = COALESCE($8, description), \
            updated_at = now() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(update.isbn)
    .bind(update.title)
    .bind(update.author_id)
    .bind(update.category_id)
    .bind(update.publisher)
    .bind(update.published_year)
    .bind(update.description)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn set_cover(pool: &PgPool, id: Uuid, cover_url: &str) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("UPDATE books SET cover_url = $2, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(cover_url)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn delete(pool: &PgPool, id: Uuid) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("DELETE FROM books WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}
