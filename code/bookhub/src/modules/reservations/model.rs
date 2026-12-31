use chrono::{DateTime, Utc};
use sqlx::FromRow;
use uuid::Uuid;

/// `reservations` 表的原始行，写路径使用。
#[derive(Debug, Clone, FromRow)]
pub struct Reservation {
    pub id: Uuid,
    pub book_id: Uuid,
    pub user_id: Uuid,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub ready_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

/// 带书名、用户名与排队序号的预约视图（对应 `RESERVATION_VIEW_SELECT`）。
#[derive(Debug, Clone, FromRow)]
pub struct ReservationRecord {
    pub id: Uuid,
    pub book_id: Uuid,
    pub book_title: String,
    pub user_id: Uuid,
    pub username: String,
    pub status: String,
    /// 仅 `waiting` 状态有值：当前在等待队列中的位置（从 1 开始）
    pub queue_position: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub ready_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
}
