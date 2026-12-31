//! BookHub：图书借阅系统后端（随章节逐步演进）。
//!
//! 分层约定：
//! - `main.rs` 只做装配：加载配置、初始化遥测、绑定端口、启动服务；
//! - `config` / `state` / `error` / `telemetry` / `routes` 是基础设施；
//! - 业务模块将在后续章节放入 `modules/`，每个模块内部按 handler / service / repo / dto / model 分层。

pub mod config;
pub mod error;
pub mod routes;
pub mod state;
pub mod telemetry;

use axum::Router;
use state::AppState;

/// 构建 BookHub 的完整路由与全局中间件。
pub fn build_router(state: AppState) -> Router {
    routes::router(state)
}
