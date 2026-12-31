//! 逾期扫描任务：把 `active` 且已过 `due_at` 的借阅置为 `overdue`，并写入当前应计罚金。

use sqlx::PgPool;

use crate::error::AppError;
use crate::state::AppState;

/// 返回 `None` 表示本实例没抢到任务锁（其他实例正在执行），`Some(n)` 为本次标记逾期数。
pub async fn scan(state: &AppState) -> Result<Option<u64>, AppError> {
    scan_pool(&state.db, state.config.loan.daily_fine_cents).await
}

pub async fn scan_pool(pool: &PgPool, daily_fine_cents: i64) -> Result<Option<u64>, AppError> {
    let mut tx = pool.begin().await?;
    if !super::try_lock(&mut tx, "overdue_scan").await? {
        return Ok(None);
    }

    let result = sqlx::query(
        r#"
        UPDATE loans
        SET status = 'overdue',
            overdue_fine_cents = GREATEST(
                0,
                CEIL(EXTRACT(EPOCH FROM (now() - due_at)) / 86400.0)::BIGINT
            ) * $1,
            updated_at = now()
        WHERE status = 'active' AND due_at < now()
        "#,
    )
    .bind(daily_fine_cents)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(result.rows_affected()))
}
