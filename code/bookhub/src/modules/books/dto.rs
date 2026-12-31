use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;
use validator::Validate;

use crate::pagination::PageQuery;

#[derive(Debug, Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct BookListQuery {
    pub keyword: Option<String>,
    pub author_id: Option<Uuid>,
    pub category_id: Option<Uuid>,
    #[serde(default)]
    pub sort: BookSort,
    // 注意：Query 提取器底层使用 serde_urlencoded，不支持 #[serde(flatten)]，分页字段直接平铺声明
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

impl BookListQuery {
    pub fn pagination(&self) -> PageQuery {
        PageQuery {
            page: self.page,
            page_size: self.page_size,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct HotBooksQuery {
    pub limit: Option<u32>,
}

impl HotBooksQuery {
    /// 默认 10 本，限制在 1..=50。
    pub fn normalized_limit(&self) -> i64 {
        i64::from(self.limit.unwrap_or(10).clamp(1, 50))
    }
}

/// 排序白名单：枚举映射到固定 SQL，绝不把用户输入拼进 ORDER BY。
#[derive(Debug, Default, Clone, Copy, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BookSort {
    #[default]
    Newest,
    TitleAsc,
    RatingDesc,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct CreateBookRequest {
    #[validate(length(min = 1, max = 200, message = "书名长度需在 1~200 之间"))]
    pub title: String,
    pub isbn: Option<String>,
    pub author_id: Uuid,
    pub category_id: Option<Uuid>,
    pub publisher: Option<String>,
    pub published_year: Option<i16>,
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct UpdateBookRequest {
    #[validate(length(min = 1, max = 200, message = "书名长度需在 1~200 之间"))]
    pub title: Option<String>,
    pub isbn: Option<String>,
    pub author_id: Option<Uuid>,
    pub category_id: Option<Uuid>,
    pub publisher: Option<String>,
    pub published_year: Option<i16>,
    pub description: Option<String>,
}

/// 图书视图：包含作者名、分类名、评分均值与可借副本数（由 SQL 计算）。
/// 实现 `Deserialize` 是为了从 Redis 缓存的 JSON 还原（第 18 章）。
#[derive(Debug, Serialize, Deserialize, sqlx::FromRow, ToSchema)]
pub struct BookResponse {
    pub id: Uuid,
    pub isbn: Option<String>,
    pub title: String,
    pub author_id: Uuid,
    pub author_name: String,
    pub category_id: Option<Uuid>,
    pub category_name: Option<String>,
    pub publisher: Option<String>,
    pub published_year: Option<i16>,
    pub description: String,
    pub cover_url: Option<String>,
    pub rating_avg: f64,
    pub rating_count: i32,
    pub available_copies: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
