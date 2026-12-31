use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::pagination::PageQuery;

use super::model::ReservationRecord;

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateReservationRequest {
    pub book_id: Uuid,
}

#[derive(Debug, Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReservationListQuery {
    pub status: Option<String>,
    pub book_id: Option<Uuid>,
    /// 仅管理员列表使用；"我的预约" 会忽略它
    pub user_id: Option<Uuid>,
    #[serde(default = "default_page")]
    pub page: u32,
    #[serde(default = "default_page_size")]
    pub page_size: u32,
}

fn default_page() -> u32 {
    1
}

fn default_page_size() -> u32 {
    10
}

impl ReservationListQuery {
    pub fn pagination(&self) -> PageQuery {
        PageQuery {
            page: self.page,
            page_size: self.page_size,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ReservationResponse {
    pub id: Uuid,
    pub book_id: Uuid,
    pub book_title: String,
    pub user_id: Uuid,
    pub username: String,
    pub status: String,
    /// 排队位置（仅 waiting 状态有值）
    pub queue_position: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub ready_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
}

impl From<ReservationRecord> for ReservationResponse {
    fn from(record: ReservationRecord) -> Self {
        Self {
            id: record.id,
            book_id: record.book_id,
            book_title: record.book_title,
            user_id: record.user_id,
            username: record.username,
            status: record.status,
            queue_position: record.queue_position,
            created_at: record.created_at,
            ready_at: record.ready_at,
            expires_at: record.expires_at,
        }
    }
}
