//! 第 10 章示例：Tower 与中间件。
//!
//! 演示 `axum::middleware::from_fn` / `from_fn_with_state` 自定义中间件，
//! 以及 tower-http 的常用层：RequestId、Trace、CORS、压缩、超时。

use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use tower_http::compression::CompressionLayer;
use tower_http::cors::{Any, CorsLayer};
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;

#[derive(Clone)]
pub struct AppState {
    pub api_key: String,
}

impl AppState {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
        }
    }
}

/// 最外层自定义中间件：调用下游后给响应补一个头。
async fn add_powered_by(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert("x-powered-by", HeaderValue::from_static("bookhub-ch10"));
    response
}

/// 带状态的中间件：校验 `x-api-key`，不通过直接返回 401，不再调用下游。
async fn require_api_key(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let provided = request
        .headers()
        .get("x-api-key")
        .and_then(|v| v.to_str().ok());
    if provided != Some(state.api_key.as_str()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": { "code": "UNAUTHORIZED", "message": "缺少或错误的 x-api-key" }
            })),
        )
            .into_response();
    }
    next.run(request).await
}

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok" }))
}

async fn info() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "name": "ch10-layers",
        "layers": ["request-id", "trace", "cors", "compression", "timeout", "custom"]
    }))
}

async fn secret() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "secret": "只有带上正确 x-api-key 才能看到" }))
}

pub fn app(state: AppState) -> Router {
    // 只对 /secret 生效的路由级中间件
    let protected =
        Router::new()
            .route("/secret", get(secret))
            .route_layer(middleware::from_fn_with_state(
                state.clone(),
                require_api_key,
            ));

    Router::new()
        .route("/health", get(health))
        .route("/info", get(info))
        .merge(protected)
        // Router::layer 后添加的层位于更外层（先接触请求）：
        // 请求顺序：Timeout → Compression → CORS → SetRequestId → PropagateRequestId → Trace → 自定义 → 路由中间件 → handler
        .layer(middleware::from_fn(add_powered_by))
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
            Duration::from_secs(5),
        ))
}
