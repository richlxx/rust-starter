//! `daily_stats` 表对应的实体。

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::FromRow;

#[derive(Debug, Clone, FromRow)]
pub struct DailyStats {
    pub stat_date: NaiveDate,
    pub loans_created: i32,
    pub loans_returned: i32,
    pub loans_overdue: i32,
    pub reservations_created: i32,
    pub new_users: i32,
    pub updated_at: DateTime<Utc>,
}
