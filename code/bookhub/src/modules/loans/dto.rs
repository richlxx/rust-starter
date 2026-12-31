use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::pagination::PageQuery;

use super::model::{LoanRecord, compute_fine};

#[derive(Debug, Deserialize, ToSchema)]
pub struct BorrowRequest {
    pub book_id: Uuid,
}

#[derive(Debug, Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LoanListQuery {
    pub status: Option<String>,
    /// 仅管理员列表使用；"我的借阅" 会忽略它
    pub user_id: Option<Uuid>,
    pub book_id: Option<Uuid>,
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

impl LoanListQuery {
    pub fn pagination(&self) -> PageQuery {
        PageQuery {
            page: self.page,
            page_size: self.page_size,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LoanResponse {
    pub id: Uuid,
    pub user_id: Uuid,
    pub username: String,
    pub book_id: Uuid,
    pub book_title: String,
    pub copy_id: Uuid,
    pub barcode: String,
    pub status: String,
    pub borrowed_at: DateTime<Utc>,
    pub due_at: DateTime<Utc>,
    pub returned_at: Option<DateTime<Utc>>,
    pub renew_count: i32,
    /// 已结算的逾期罚金（归还时写入）
    pub overdue_fine_cents: i64,
    /// 未归还且已过期
    pub is_overdue: bool,
    /// 当前应付罚金：未归还按当前时间实时估算，已归还取结算值
    pub current_fine_cents: i64,
}

impl LoanResponse {
    pub fn from_record(record: LoanRecord, daily_fine_cents: i64, now: DateTime<Utc>) -> Self {
        let is_open = record.returned_at.is_none();
        let is_overdue = is_open && record.due_at < now;
        let current_fine_cents = if is_open {
            compute_fine(record.due_at, now, daily_fine_cents)
        } else {
            record.overdue_fine_cents
        };
        Self {
            id: record.id,
            user_id: record.user_id,
            username: record.username,
            book_id: record.book_id,
            book_title: record.book_title,
            copy_id: record.copy_id,
            barcode: record.barcode,
            status: record.status,
            borrowed_at: record.borrowed_at,
            due_at: record.due_at,
            returned_at: record.returned_at,
            renew_count: record.renew_count,
            overdue_fine_cents: record.overdue_fine_cents,
            is_overdue,
            current_fine_cents,
        }
    }
}
