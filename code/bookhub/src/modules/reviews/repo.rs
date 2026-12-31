//! 评价数据访问：写路径在事务内执行，同时维护 `books` 上的评分聚合列。

use sqlx::postgres::Postgres;
use sqlx::{AssertSqlSafe, PgConnection, PgPool, QueryBuilder};
use uuid::Uuid;

use crate::pagination::PageResponse;

use super::model::{Review, ReviewRecord};

const REVIEW_VIEW_SELECT: &str = "\
SELECT r.id, r.book_id, b.title AS book_title, r.user_id, u.username, \
       r.rating, r.content, r.created_at, r.updated_at \
FROM reviews r \
JOIN books b ON b.id = r.book_id \
JOIN users u ON u.id = r.user_id";

pub async fn find_view(pool: &PgPool, id: Uuid) -> Result<Option<ReviewRecord>, sqlx::Error> {
    let sql = format!("{REVIEW_VIEW_SELECT} WHERE r.id = $1");
    sqlx::query_as::<_, ReviewRecord>(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn list_by_book(
    pool: &PgPool,
    book_id: Uuid,
    page: u32,
    page_size: u32,
) -> Result<PageResponse<ReviewRecord>, sqlx::Error> {
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM reviews WHERE book_id = $1")
        .bind(book_id)
        .fetch_one(pool)
        .await?;

    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(REVIEW_VIEW_SELECT);
    qb.push(" WHERE r.book_id = ").push_bind(book_id);
    qb.push(" ORDER BY r.created_at DESC, r.id DESC");
    qb.push(" LIMIT ").push_bind(i64::from(page_size));
    qb.push(" OFFSET ")
        .push_bind(i64::from(page - 1) * i64::from(page_size));
    let items: Vec<ReviewRecord> = qb.build_query_as().fetch_all(pool).await?;
    Ok(PageResponse {
        items,
        total,
        page,
        page_size,
    })
}

pub async fn insert(
    conn: &mut PgConnection,
    id: Uuid,
    book_id: Uuid,
    user_id: Uuid,
    rating: i16,
    content: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO reviews (id, book_id, user_id, rating, content) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(book_id)
    .bind(user_id)
    .bind(rating)
    .bind(content)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn find_for_update(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<Review>, sqlx::Error> {
    sqlx::query_as::<_, Review>("SELECT * FROM reviews WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
}

pub async fn update(
    conn: &mut PgConnection,
    id: Uuid,
    rating: i16,
    content: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE reviews SET rating = $2, content = $3, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(rating)
        .bind(content)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn delete(conn: &mut PgConnection, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM reviews WHERE id = $1")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// 用增量调整图书的评分聚合值（rating_sum / rating_count 均为 INTEGER）。
pub async fn adjust_book_rating(
    conn: &mut PgConnection,
    book_id: Uuid,
    sum_delta: i32,
    count_delta: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE books SET rating_sum = rating_sum + $2, rating_count = rating_count + $3, \
         updated_at = now() WHERE id = $1",
    )
    .bind(book_id)
    .bind(sum_delta)
    .bind(count_delta)
    .execute(&mut *conn)
    .await?;
    Ok(())
}
