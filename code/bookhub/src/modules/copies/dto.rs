use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use super::model::BookCopy;

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct CreateCopyRequest {
    #[validate(length(min = 3, max = 40, message = "条码长度需在 3~40 之间"))]
    pub barcode: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateCopyStatusRequest {
    pub status: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CopyResponse {
    pub id: Uuid,
    pub book_id: Uuid,
    pub barcode: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<BookCopy> for CopyResponse {
    fn from(copy: BookCopy) -> Self {
        Self {
            id: copy.id,
            book_id: copy.book_id,
            barcode: copy.barcode,
            status: copy.status,
            created_at: copy.created_at,
            updated_at: copy.updated_at,
        }
    }
}
