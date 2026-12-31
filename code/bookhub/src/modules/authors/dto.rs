use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use super::model::Author;

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct CreateAuthorRequest {
    #[validate(length(min = 1, max = 120, message = "作者名长度需在 1~120 之间"))]
    pub name: String,
    pub bio: Option<String>,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct UpdateAuthorRequest {
    #[validate(length(min = 1, max = 120, message = "作者名长度需在 1~120 之间"))]
    pub name: Option<String>,
    pub bio: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AuthorResponse {
    pub id: Uuid,
    pub name: String,
    pub bio: String,
    pub created_at: DateTime<Utc>,
}

impl From<Author> for AuthorResponse {
    fn from(author: Author) -> Self {
        Self {
            id: author.id,
            name: author.name,
            bio: author.bio,
            created_at: author.created_at,
        }
    }
}
