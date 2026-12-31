use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;

use super::model::DailyStats;

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct StatsOverviewResponse {
    pub generated_at: DateTime<Utc>,
    /// 当前实时计数（直接查询业务表，反映此刻状态）
    pub realtime: RealtimeStats,
    /// 最近 7 天每日聚合（来自 daily_stats，按日期倒序）
    pub daily: Vec<DailyStatsResponse>,
}

#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct RealtimeStats {
    pub total_users: i64,
    pub total_books: i64,
    pub total_copies: i64,
    pub available_copies: i64,
    pub open_loans: i64,
    pub overdue_loans: i64,
    pub open_reservations: i64,
    pub total_loans: i64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DailyStatsResponse {
    pub stat_date: NaiveDate,
    pub loans_created: i32,
    pub loans_returned: i32,
    pub loans_overdue: i32,
    pub reservations_created: i32,
    pub new_users: i32,
    pub updated_at: DateTime<Utc>,
}

impl From<DailyStats> for DailyStatsResponse {
    fn from(value: DailyStats) -> Self {
        Self {
            stat_date: value.stat_date,
            loans_created: value.loans_created,
            loans_returned: value.loans_returned,
            loans_overdue: value.loans_overdue,
            reservations_created: value.reservations_created,
            new_users: value.new_users,
            updated_at: value.updated_at,
        }
    }
}
