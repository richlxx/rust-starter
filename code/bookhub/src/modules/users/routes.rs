//! 用户与认证路由：挂载在 `/api/v1` 下。

use axum::Router;
use axum::routing::{get, post};

use crate::state::AppState;

use super::handler;

/// 认证接口：在 `routes.rs` 中单独挂载更严格的按 IP 限流中间件。
pub fn auth_router() -> Router<AppState> {
    Router::new()
        .route("/auth/register", post(handler::register))
        .route("/auth/login", post(handler::login))
        .route("/auth/refresh", post(handler::refresh))
        .route("/auth/logout", post(handler::logout))
}

/// 登录后用户接口：与其它业务路由一起走通用 API 限流。
pub fn me_router() -> Router<AppState> {
    Router::new().route("/users/me", get(handler::me))
}
