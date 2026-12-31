use chrono::{DateTime, Utc};
use sqlx::FromRow;
use uuid::Uuid;

/// `reviews` 表的原始行，写路径使用。
#[derive(Debug, Clone, FromRow)]
pub struct Review {
    pub id: Uuid,
    pub book_id: Uuid,
    pub user_id: Uuid,
    pub rating: i16,
    pub content: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 带书名与用户名的评价视图（对应 `REVIEW_VIEW_SELECT`）。
#[derive(Debug, Clone, FromRow)]
pub struct ReviewRecord {
    pub id: Uuid,
    pub book_id: Uuid,
    pub book_title: String,
    pub user_id: Uuid,
    pub username: String,
    pub rating: i16,
    pub content: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
