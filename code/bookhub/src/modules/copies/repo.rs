use sqlx::PgPool;
use uuid::Uuid;

use super::model::BookCopy;

pub async fn insert(
    pool: &PgPool,
    id: Uuid,
    book_id: Uuid,
    barcode: &str,
) -> Result<BookCopy, sqlx::Error> {
    sqlx::query_as::<_, BookCopy>(
        "INSERT INTO book_copies (id, book_id, barcode) VALUES ($1, $2, $3) RETURNING *",
    )
    .bind(id)
    .bind(book_id)
    .bind(barcode)
    .fetch_one(pool)
    .await
}

pub async fn list_by_book(pool: &PgPool, book_id: Uuid) -> Result<Vec<BookCopy>, sqlx::Error> {
    sqlx::query_as::<_, BookCopy>(
        "SELECT * FROM book_copies WHERE book_id = $1 ORDER BY created_at, id",
    )
    .bind(book_id)
    .fetch_all(pool)
    .await
}

pub async fn find_by_id(pool: &PgPool, id: Uuid) -> Result<Option<BookCopy>, sqlx::Error> {
    sqlx::query_as::<_, BookCopy>("SELECT * FROM book_copies WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn find_for_update(
    conn: &mut sqlx::PgConnection,
    id: Uuid,
) -> Result<Option<BookCopy>, sqlx::Error> {
    sqlx::query_as::<_, BookCopy>("SELECT * FROM book_copies WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
}

/// 是否存在未归还的借阅记录。
pub async fn has_open_loan(
    conn: &mut sqlx::PgConnection,
    copy_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM loans WHERE copy_id = $1 AND status IN ('active', 'overdue'))",
    )
    .bind(copy_id)
    .fetch_one(&mut *conn)
    .await
}

pub async fn update_status(
    conn: &mut sqlx::PgConnection,
    id: Uuid,
    status: &str,
) -> Result<Option<BookCopy>, sqlx::Error> {
    sqlx::query_as::<_, BookCopy>(
        "UPDATE book_copies SET status = $2, updated_at = now() WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(status)
    .fetch_optional(&mut *conn)
    .await
}
