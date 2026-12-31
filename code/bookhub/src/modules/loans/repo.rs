//! 借阅数据访问：写路径全部在事务内执行，函数接受 `&mut PgConnection`。

use sqlx::postgres::Postgres;
use sqlx::{AssertSqlSafe, PgConnection, PgPool, QueryBuilder};
use uuid::Uuid;

use crate::pagination::PageResponse;

use super::model::{Loan, LoanRecord};

pub const LOAN_VIEW_SELECT: &str = "\
SELECT l.id, l.user_id, u.username, l.book_id, b.title AS book_title, \
       l.copy_id, bc.barcode, l.status, l.borrowed_at, l.due_at, l.returned_at, \
       l.renew_count, l.overdue_fine_cents \
FROM loans l \
JOIN users u ON u.id = l.user_id \
JOIN books b ON b.id = l.book_id \
JOIN book_copies bc ON bc.id = l.copy_id";

pub struct LoanFilter<'a> {
    pub user_id: Option<Uuid>,
    pub book_id: Option<Uuid>,
    pub status: Option<&'a str>,
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, filter: &LoanFilter<'_>) {
    qb.push(" WHERE 1 = 1");
    if let Some(user_id) = filter.user_id {
        qb.push(" AND l.user_id = ").push_bind(user_id);
    }
    if let Some(book_id) = filter.book_id {
        qb.push(" AND l.book_id = ").push_bind(book_id);
    }
    if let Some(status) = filter.status {
        qb.push(" AND l.status = ").push_bind(status);
    }
}

pub async fn list(
    pool: &PgPool,
    filter: &LoanFilter<'_>,
    page: u32,
    page_size: u32,
) -> Result<PageResponse<LoanRecord>, sqlx::Error> {
    let mut count_qb: QueryBuilder<Postgres> = QueryBuilder::new("SELECT count(*) FROM loans l");
    push_filters(&mut count_qb, filter);
    let total: i64 = count_qb.build_query_scalar().fetch_one(pool).await?;

    let mut list_qb: QueryBuilder<Postgres> = QueryBuilder::new(LOAN_VIEW_SELECT);
    push_filters(&mut list_qb, filter);
    list_qb.push(" ORDER BY l.borrowed_at DESC, l.id DESC");
    list_qb.push(" LIMIT ").push_bind(i64::from(page_size));
    list_qb
        .push(" OFFSET ")
        .push_bind(i64::from(page - 1) * i64::from(page_size));

    let items: Vec<LoanRecord> = list_qb.build_query_as().fetch_all(pool).await?;
    Ok(PageResponse {
        items,
        total,
        page,
        page_size,
    })
}

pub async fn find_record(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<LoanRecord>, sqlx::Error> {
    let sql = format!("{LOAN_VIEW_SELECT} WHERE l.id = $1");
    sqlx::query_as::<_, LoanRecord>(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
}

/// 事务级咨询锁：同一用户/同一本书的借阅写操作串行执行，事务结束自动释放。
pub async fn lock_user(conn: &mut PgConnection, user_id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("user:{user_id}"))
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn lock_book(conn: &mut PgConnection, book_id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("book:{book_id}"))
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn user_status(
    conn: &mut PgConnection,
    user_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT status FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(&mut *conn)
        .await
}

pub async fn book_exists(conn: &mut PgConnection, book_id: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM books WHERE id = $1)")
        .bind(book_id)
        .fetch_one(&mut *conn)
        .await
}

pub async fn count_open_loans(conn: &mut PgConnection, user_id: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM loans WHERE user_id = $1 AND status IN ('active', 'overdue')",
    )
    .bind(user_id)
    .fetch_one(&mut *conn)
    .await
}

pub async fn has_overdue_loans(
    conn: &mut PgConnection,
    user_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM loans \
         WHERE user_id = $1 AND status IN ('active', 'overdue') AND due_at < now())",
    )
    .bind(user_id)
    .fetch_one(&mut *conn)
    .await
}

pub async fn has_open_loan_for_book(
    conn: &mut PgConnection,
    user_id: Uuid,
    book_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM loans \
         WHERE user_id = $1 AND book_id = $2 AND status IN ('active', 'overdue'))",
    )
    .bind(user_id)
    .bind(book_id)
    .fetch_one(&mut *conn)
    .await
}

/// 原子地挑选一个可用副本并标记为借出。
///
/// `FOR UPDATE SKIP LOCKED` 让并发请求跳过已被其他事务锁定的副本，
/// 各自拿到不同的副本；没有可用副本时返回 `None`。
pub async fn pick_available_copy(
    conn: &mut PgConnection,
    book_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "UPDATE book_copies SET status = 'borrowed', updated_at = now() \
         WHERE id = ( \
             SELECT id FROM book_copies \
             WHERE book_id = $1 AND status = 'available' \
             ORDER BY created_at, id \
             FOR UPDATE SKIP LOCKED \
             LIMIT 1 \
         ) \
         RETURNING id",
    )
    .bind(book_id)
    .fetch_optional(&mut *conn)
    .await
}

pub async fn insert_loan(
    conn: &mut PgConnection,
    id: Uuid,
    user_id: Uuid,
    book_id: Uuid,
    copy_id: Uuid,
    loan_days: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO loans (id, user_id, book_id, copy_id, status, borrowed_at, due_at) \
         VALUES ($1, $2, $3, $4, 'active', now(), now() + make_interval(days => $5))",
    )
    .bind(id)
    .bind(user_id)
    .bind(book_id)
    .bind(copy_id)
    .bind(loan_days as i32)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// 未归还的借阅记录加行锁（`FOR UPDATE`），用于归还 / 续借。
pub async fn find_loan_for_update(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<Loan>, sqlx::Error> {
    sqlx::query_as::<_, Loan>("SELECT * FROM loans WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
}

pub async fn close_loan(
    conn: &mut PgConnection,
    id: Uuid,
    returned_at: chrono::DateTime<chrono::Utc>,
    fine_cents: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE loans SET status = 'returned', returned_at = $2, overdue_fine_cents = $3, \
         updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(returned_at)
    .bind(fine_cents)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn release_copy(conn: &mut PgConnection, copy_id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE book_copies SET status = 'available', updated_at = now() WHERE id = $1")
        .bind(copy_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn extend_due_date(
    conn: &mut PgConnection,
    id: Uuid,
    extra_days: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE loans SET due_at = due_at + make_interval(days => $2), \
         renew_count = renew_count + 1, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(extra_days as i32)
    .execute(&mut *conn)
    .await?;
    Ok(())
}
