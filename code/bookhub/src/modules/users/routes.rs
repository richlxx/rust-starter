//! 用户模块路由：挂载在 `/api/v1` 下。

use axum::Router;
use axum::routing::post;

use crate::state::AppState;

use super::handler;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/auth/register", post(handler::register))
        .route("/auth/login", post(handler::login))
}
