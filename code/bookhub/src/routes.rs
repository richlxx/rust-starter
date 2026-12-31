//! 路由装配：后续章节会在这里挂载 `/api/v1` 下的各业务模块。

use axum::Json;
use axum::Router;
use axum::routing::get;

pub fn router() -> Router {
    Router::new().route("/health/live", get(live))
}

/// 存活探针：进程还在运行就返回 200。
async fn live() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "service": "bookhub",
        "version": env!("CARGO_PKG_VERSION"),
    }))
}
