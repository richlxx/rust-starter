//! 预约数据访问：队列排序统一使用 `(created_at, id)` 元组，保证先来先得且次序稳定。

use sqlx::postgres::Postgres;
use sqlx::{AssertSqlSafe, PgConnection, PgPool, QueryBuilder};
use uuid::Uuid;

use crate::pagination::PageResponse;

use super::model::{Reservation, ReservationRecord};

pub const RESERVATION_VIEW_SELECT: &str = "\
SELECT r.id, r.book_id, b.title AS book_title, r.user_id, u.username, r.status, \
       CASE WHEN r.status = 'waiting' THEN ( \
           SELECT count(*) + 1 FROM reservations r2 \
           WHERE r2.book_id = r.book_id AND r2.status = 'waiting' \
             AND (r2.created_at, r2.id) < (r.created_at, r.id) \
       ) ELSE NULL END AS queue_position, \
       r.created_at, r.ready_at, r.expires_at \
FROM reservations r \
JOIN books b ON b.id = r.book_id \
JOIN users u ON u.id = r.user_id";

pub struct ReservationFilter<'a> {
    pub book_id: Option<Uuid>,
    pub user_id: Option<Uuid>,
    pub status: Option<&'a str>,
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, filter: &ReservationFilter<'_>) {
    qb.push(" WHERE 1 = 1");
    if let Some(book_id) = filter.book_id {
        qb.push(" AND r.book_id = ").push_bind(book_id);
    }
    if let Some(user_id) = filter.user_id {
        qb.push(" AND r.user_id = ").push_bind(user_id);
    }
    if let Some(status) = filter.status {
        qb.push(" AND r.status = ").push_bind(status);
    }
}

pub async fn list(
    pool: &PgPool,
    filter: &ReservationFilter<'_>,
    page: u32,
    page_size: u32,
) -> Result<PageResponse<ReservationRecord>, sqlx::Error> {
    let mut count_qb: QueryBuilder<Postgres> =
        QueryBuilder::new("SELECT count(*) FROM reservations r");
    push_filters(&mut count_qb, filter);
    let total: i64 = count_qb.build_query_scalar().fetch_one(pool).await?;

    let mut list_qb: QueryBuilder<Postgres> = QueryBuilder::new(RESERVATION_VIEW_SELECT);
    push_filters(&mut list_qb, filter);
    list_qb.push(" ORDER BY r.created_at DESC, r.id DESC");
    list_qb.push(" LIMIT ").push_bind(i64::from(page_size));
    list_qb
        .push(" OFFSET ")
        .push_bind(i64::from(page - 1) * i64::from(page_size));

    let items: Vec<ReservationRecord> = list_qb.build_query_as().fetch_all(pool).await?;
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
) -> Result<Option<ReservationRecord>, sqlx::Error> {
    let sql = format!("{RESERVATION_VIEW_SELECT} WHERE r.id = $1");
    sqlx::query_as::<_, ReservationRecord>(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
}

pub async fn book_exists(conn: &mut PgConnection, book_id: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM books WHERE id = $1)")
        .bind(book_id)
        .fetch_one(&mut *conn)
        .await
}

pub async fn find_book_id(
    conn: &mut PgConnection,
    reservation_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT book_id FROM reservations WHERE id = $1")
        .bind(reservation_id)
        .fetch_optional(&mut *conn)
        .await
}

pub async fn has_open_reservation(
    conn: &mut PgConnection,
    book_id: Uuid,
    user_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM reservations \
         WHERE book_id = $1 AND user_id = $2 AND status IN ('waiting', 'ready'))",
    )
    .bind(book_id)
    .bind(user_id)
    .fetch_one(&mut *conn)
    .await
}

pub async fn count_available_copies(
    conn: &mut PgConnection,
    book_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM book_copies WHERE book_id = $1 AND status = 'available'",
    )
    .bind(book_id)
    .fetch_one(&mut *conn)
    .await
}

/// 未过期的 `ready` 预约数量（每个待取预约都“认领”了一个可借副本）。
pub async fn count_active_ready(
    conn: &mut PgConnection,
    book_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM reservations \
         WHERE book_id = $1 AND status = 'ready' \
           AND (expires_at IS NULL OR expires_at > now())",
    )
    .bind(book_id)
    .fetch_one(&mut *conn)
    .await
}

/// 是否存在阻塞续借的预约：排队中的，或尚未过期的待取预约。
pub async fn has_blocking_reservations(
    conn: &mut PgConnection,
    book_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM reservations \
         WHERE book_id = $1 AND status IN ('waiting', 'ready') \
           AND (status = 'waiting' OR expires_at IS NULL OR expires_at > now()))",
    )
    .bind(book_id)
    .fetch_one(&mut *conn)
    .await
}

/// 惰性清理：把已过取书期限的 `ready` 预约标记为 `expired`。
pub async fn expire_overdue_ready(
    conn: &mut PgConnection,
    book_id: Uuid,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE reservations SET status = 'expired', updated_at = now() \
         WHERE book_id = $1 AND status = 'ready' \
           AND expires_at IS NOT NULL AND expires_at <= now()",
    )
    .bind(book_id)
    .execute(&mut *conn)
    .await?;
    Ok(result.rows_affected())
}

pub async fn insert(
    conn: &mut PgConnection,
    id: Uuid,
    book_id: Uuid,
    user_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO reservations (id, book_id, user_id) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(book_id)
        .bind(user_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn find_for_update(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<Reservation>, sqlx::Error> {
    sqlx::query_as::<_, Reservation>("SELECT * FROM reservations WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
}

pub async fn cancel(conn: &mut PgConnection, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE reservations SET status = 'cancelled', updated_at = now() WHERE id = $1")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// 用户成功借到该书：把他在该书上的进行中预约（waiting / ready）一并标记为履约。
pub async fn fulfill_open_reservations(
    conn: &mut PgConnection,
    book_id: Uuid,
    user_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE reservations SET status = 'fulfilled', updated_at = now() \
         WHERE book_id = $1 AND user_id = $2 AND status IN ('waiting', 'ready')",
    )
    .bind(book_id)
    .bind(user_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// 队首的 waiting 预约（先来先得），加行锁。
pub async fn next_waiting_for_update(
    conn: &mut PgConnection,
    book_id: Uuid,
) -> Result<Option<Reservation>, sqlx::Error> {
    sqlx::query_as::<_, Reservation>(
        "SELECT * FROM reservations \
         WHERE book_id = $1 AND status = 'waiting' \
         ORDER BY created_at, id LIMIT 1 FOR UPDATE",
    )
    .bind(book_id)
    .fetch_optional(&mut *conn)
    .await
}

/// 把预约提升为待取，并设置取书期限（数据库时钟 + hold_days 天）。
pub async fn promote_ready(
    conn: &mut PgConnection,
    id: Uuid,
    hold_days: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE reservations SET status = 'ready', ready_at = now(), \
         expires_at = now() + make_interval(days => $2), updated_at = now() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(hold_days as i32)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// 用户在该书上的 `ready` 预约（用于借书时履约），加行锁。
pub async fn find_ready_for_user_for_update(
    conn: &mut PgConnection,
    book_id: Uuid,
    user_id: Uuid,
) -> Result<Option<Reservation>, sqlx::Error> {
    sqlx::query_as::<_, Reservation>(
        "SELECT * FROM reservations \
         WHERE book_id = $1 AND user_id = $2 AND status = 'ready' \
         ORDER BY ready_at, id LIMIT 1 FOR UPDATE",
    )
    .bind(book_id)
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await
}
