//! 应用共享状态：所有 handler 通过 `State<AppState>` 访问。
//!
//! `AppState` 必须廉价可克隆：内部只放 `Arc` 化的资源。
//! 后续章节会陆续加入数据库连接池（`PgPool`）与 Redis 客户端。

use std::sync::Arc;

use crate::config::AppConfig;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
}

impl AppState {
    pub fn new(config: AppConfig) -> Self {
        Self { config: Arc::new(config) }
    }
}
