//! BookHub：图书借阅系统后端（随章节逐步演进）。
//!
//! 分层约定：
//! - `main.rs` 只做装配：加载配置、初始化遥测、连接数据库、绑定端口、启动服务；
//! - `config` / `state` / `error` / `telemetry` / `routes` / `db` 是基础设施；
//! - 业务模块将放入 `modules/`，每个模块内部按 handler / service / repo / dto / model 分层。

pub mod auth;
pub mod cache;
pub mod config;
pub mod db;
pub mod error;
pub mod idempotency;
pub mod jobs;
pub mod metrics;
pub mod modules;
pub mod openapi;
pub mod pagination;
pub mod rate_limit;
pub mod routes;
pub mod security;
pub mod state;
pub mod telemetry;

use axum::Router;
use state::AppState;

/// 构建 BookHub 的完整路由与全局中间件。
pub fn build_router(state: AppState) -> Router {
    routes::router(state)
}
