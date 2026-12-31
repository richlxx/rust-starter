//! 每日统计聚合任务：把业务表的当日明细汇总写入 `daily_stats`（幂等 upsert）。

use chrono::{NaiveDate, TimeDelta, Utc};
use sqlx::PgPool;

use crate::error::AppError;
use crate::modules::stats::model::DailyStats;
use crate::modules::stats::repo;
use crate::state::AppState;

/// 聚合指定 UTC 日期；返回 `None` 表示没抢到任务锁。
pub async fn rollup_day(pool: &PgPool, date: NaiveDate) -> Result<Option<DailyStats>, AppError> {
    let mut tx = pool.begin().await?;
    if !super::try_lock(&mut tx, "stats_rollup").await? {
        return Ok(None);
    }
    let stats = repo::upsert_day(&mut tx, date).await?;
    tx.commit().await?;
    Ok(Some(stats))
}

/// 定时循环调用：聚合「昨天」（UTC）的统计。重复执行安全，可用于补数与容错。
pub async fn rollup_yesterday(state: &AppState) -> Result<Option<DailyStats>, AppError> {
    let yesterday = Utc::now().date_naive() - TimeDelta::days(1);
    rollup_day(&state.db, yesterday).await
}
