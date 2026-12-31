//! 预约过期清理任务：把超时未取的 `ready` 预约置为 `expired`，并把释放出的名额顺延给队首等待者。

use uuid::Uuid;

use crate::error::AppError;
use crate::modules::loans::repo as loans_repo;
use crate::modules::reservations::{repo as reservations_repo, service as reservations_service};
use crate::state::AppState;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SweepSummary {
    pub expired: u64,
    pub promoted: u64,
}

/// 返回 `None` 表示本实例没抢到任务锁（其他实例正在执行）。
pub async fn sweep(state: &AppState) -> Result<Option<SweepSummary>, AppError> {
    let hold_days = state.config.loan.reservation_hold_days;
    let mut tx = state.db.begin().await?;
    if !super::try_lock(&mut tx, "reservation_sweep").await? {
        return Ok(None);
    }

    // 先找出存在过期待取预约的图书（按 book_id 排序，保证多任务并发时锁顺序一致）
    let book_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT book_id FROM reservations \
         WHERE status = 'ready' AND expires_at IS NOT NULL AND expires_at <= now() \
         ORDER BY book_id",
    )
    .fetch_all(&mut *tx)
    .await?;

    let mut summary = SweepSummary::default();
    for book_id in book_ids {
        loans_repo::lock_book(&mut tx, book_id).await?;
        summary.expired += reservations_repo::expire_overdue_ready(&mut tx, book_id).await?;
        // 过期可能释放多个待取名额，循环提升直到没有可借副本或队列为空
        while reservations_service::promote_next_waiting(&mut tx, book_id, hold_days)
            .await?
            .is_some()
        {
            summary.promoted += 1;
        }
    }

    tx.commit().await?;
    Ok(Some(summary))
}
