//! 第 7 章：第一个 axum 服务。
//!
//! 演示 Router、路由注册、Path 提取器，以及几种常见的 handler 返回类型。

use axum::Json;
use axum::Router;
use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use serde::Serialize;

#[derive(Serialize)]
struct Greeting {
    message: String,
}

/// 构建整个应用的路由。
/// 抽成函数后，`main` 与集成测试可以共用同一份路由定义。
pub fn app() -> Router {
    Router::new()
        .route("/", get(root))
        .route("/health", get(health))
        .route("/hello/{name}", get(hello))
        .route("/teapot", get(teapot))
}

/// 返回 `&'static str`：响应体直接是纯文本，状态码 200。
async fn root() -> &'static str {
    "欢迎使用 BookHub API 的起步版本！"
}

/// 返回 `Json<T>`：自动序列化为 JSON，并设置 `content-type: application/json`。
async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok" }))
}

/// `Path<String>` 提取路径参数 `{name}`；`Json<Greeting>` 作为响应。
async fn hello(Path(name): Path<String>) -> Json<Greeting> {
    Json(Greeting {
        message: format!("你好，{name}！"),
    })
}

/// 返回 `impl IntoResponse`：手工组合状态码与响应体。
async fn teapot() -> impl IntoResponse {
    (StatusCode::IM_A_TEAPOT, "I'm a teapot")
}
