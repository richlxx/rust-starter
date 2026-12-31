//! 路由装配与全局中间件：后续章节会在这里挂载 `/api/v1` 下的各业务模块。

use std::time::Duration;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use tower_http::compression::CompressionLayer;
use tower_http::cors::{Any, CorsLayer};
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;

use crate::state::AppState;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health/live", get(live))
        // Router::layer 后添加的层位于更外层（先接触请求）：
        // 请求顺序：BodyLimit → Timeout → Compression → CORS → SetRequestId → PropagateRequestId → Trace → handler
        .layer(TraceLayer::new_for_http())
        .layer(PropagateRequestIdLayer::x_request_id())
        .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        )
        .layer(CompressionLayer::new())
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(10),
        ))
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .with_state(state)
}

/// 存活探针：进程还在运行就返回 200。
async fn live(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "service": "bookhub",
        "version": env!("CARGO_PKG_VERSION"),
        "env": state.config.app.env,
    }))
}
