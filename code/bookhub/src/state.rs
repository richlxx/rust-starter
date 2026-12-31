//! 应用共享状态：所有 handler 通过 `State<AppState>` 访问。
//!
//! `AppState` 必须廉价可克隆：内部只放 `Arc` 化的资源与连接池句柄。

use std::sync::Arc;

use sqlx::PgPool;

use crate::config::AppConfig;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub db: PgPool,
}

impl AppState {
    pub fn new(config: AppConfig, db: PgPool) -> Self {
        Self { config: Arc::new(config), db }
    }
}
