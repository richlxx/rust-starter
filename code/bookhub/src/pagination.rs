//! 通用分页类型：查询参数与响应结构。

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct PageQuery {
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

impl PageQuery {
    /// 规范化：page 至少为 1，page_size 限制在 1..=50。
    pub fn normalized(&self) -> (u32, u32) {
        (self.page.max(1), self.page_size.clamp(1, 50))
    }

    pub fn offset(&self, page: u32, page_size: u32) -> i64 {
        i64::from(page - 1) * i64::from(page_size)
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PageResponse<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub page: u32,
    pub page_size: u32,
}
