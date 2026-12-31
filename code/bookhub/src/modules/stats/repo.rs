use chrono::NaiveDate;
use sqlx::{PgConnection, PgPool};

use super::dto::RealtimeStats;
use super::model::DailyStats;

/// 按 UTC 日期统计并写入 `daily_stats`（幂等 upsert，可重复执行补数）。
///
/// 口径说明（统一按 UTC 自然日）：
/// - `loans_created`：当日借出的借阅数
/// - `loans_returned`：当日归还的借阅数
/// - `loans_overdue`：到期日为该日且已逾期（当前逾期或逾期后归还）的借阅数
/// - `reservations_created`：当日新建的预约数（任意状态）
/// - `new_users`：当日注册的新用户数
pub async fn upsert_day(
    conn: &mut PgConnection,
    date: NaiveDate,
) -> Result<DailyStats, sqlx::Error> {
    sqlx::query_as::<_, DailyStats>(
        r#"
        INSERT INTO daily_stats (
            stat_date, loans_created, loans_returned, loans_overdue,
            reservations_created, new_users, updated_at
        )
        VALUES (
            $1,
            (SELECT COUNT(*)::int FROM loans WHERE (borrowed_at AT TIME ZONE 'UTC')::date = $1),
            (SELECT COUNT(*)::int FROM loans
              WHERE status = 'returned' AND returned_at IS NOT NULL
                AND (returned_at AT TIME ZONE 'UTC')::date = $1),
            (SELECT COUNT(*)::int FROM loans
              WHERE (due_at AT TIME ZONE 'UTC')::date = $1
                AND (status = 'overdue' OR (returned_at IS NOT NULL AND returned_at > due_at))),
            (SELECT COUNT(*)::int FROM reservations WHERE (created_at AT TIME ZONE 'UTC')::date = $1),
            (SELECT COUNT(*)::int FROM users WHERE (created_at AT TIME ZONE 'UTC')::date = $1),
            now()
        )
        ON CONFLICT (stat_date) DO UPDATE SET
            loans_created = EXCLUDED.loans_created,
            loans_returned = EXCLUDED.loans_returned,
            loans_overdue = EXCLUDED.loans_overdue,
            reservations_created = EXCLUDED.reservations_created,
            new_users = EXCLUDED.new_users,
            updated_at = now()
        RETURNING stat_date, loans_created, loans_returned, loans_overdue,
                  reservations_created, new_users, updated_at
        "#,
    )
    .bind(date)
    .fetch_one(&mut *conn)
    .await
}

pub async fn list_recent(pool: &PgPool, limit: i64) -> Result<Vec<DailyStats>, sqlx::Error> {
    sqlx::query_as::<_, DailyStats>(
        "SELECT stat_date, loans_created, loans_returned, loans_overdue, \
                reservations_created, new_users, updated_at \
         FROM daily_stats ORDER BY stat_date DESC LIMIT $1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// 实时总数：一次查询用子查询聚合各业务表当前状态。
pub async fn realtime(pool: &PgPool) -> Result<RealtimeStats, sqlx::Error> {
    sqlx::query_as::<_, RealtimeStats>(
        r#"
        SELECT
            (SELECT COUNT(*) FROM users) AS total_users,
            (SELECT COUNT(*) FROM books) AS total_books,
            (SELECT COUNT(*) FROM book_copies) AS total_copies,
            (SELECT COUNT(*) FROM book_copies WHERE status = 'available') AS available_copies,
            (SELECT COUNT(*) FROM loans WHERE status IN ('active', 'overdue')) AS open_loans,
            (SELECT COUNT(*) FROM loans WHERE status = 'overdue') AS overdue_loans,
            (SELECT COUNT(*) FROM reservations WHERE status IN ('waiting', 'ready')) AS open_reservations,
            (SELECT COUNT(*) FROM loans) AS total_loans
        "#,
    )
    .fetch_one(pool)
    .await
}
