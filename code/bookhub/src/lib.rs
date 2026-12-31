//! BookHub：图书借阅系统后端（随章节逐步演进）。
//!
//! 当前阶段（ch08）：应用骨架——`main` 只负责启动，路由集中在 `routes` 模块，
//! `build_router` 同时供集成测试使用。

pub mod routes;

use axum::Router;

/// 构建 BookHub 的完整路由。
pub fn build_router() -> Router {
    routes::router()
}
