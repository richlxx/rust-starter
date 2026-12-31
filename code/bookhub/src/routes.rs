//! 路由装配与全局中间件：后续章节会在这里挂载 `/api/v1` 下的各业务模块。

use std::time::Duration;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderName, HeaderValue, Method, Request, StatusCode, header};
use axum::middleware;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;
use tower_http::compression::CompressionLayer;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::services::ServeDir;
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::{DefaultOnResponse, TraceLayer};
use utoipa::OpenApi as _;

use crate::idempotency::idempotency_middleware;
use crate::modules::audit::middleware::audit_middleware;
use crate::rate_limit;
use crate::state::AppState;
use crate::{cache, db, metrics, security, telemetry};

pub fn router(state: AppState) -> Router {
    let uploads_dir = state.config.storage.uploads_dir.clone();

    // 认证接口：按客户端 IP 更严格限流
    let auth_routes = crate::modules::users::routes::auth_router().route_layer(
        middleware::from_fn_with_state(state.clone(), rate_limit::auth_rate_limit),
    );

    // 业务接口：按登录用户（未登录回退 IP）限流
    let business_routes = Router::new()
        .merge(crate::modules::users::routes::me_router())
        .merge(crate::modules::authors::routes::router())
        .merge(crate::modules::categories::routes::router())
        .merge(crate::modules::books::routes::router())
        .merge(crate::modules::copies::routes::router())
        .merge(crate::modules::loans::routes::router())
        .merge(crate::modules::reviews::routes::router())
        .merge(crate::modules::reservations::routes::router())
        .merge(crate::modules::audit::routes::router())
        .merge(crate::modules::stats::routes::router())
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            rate_limit::api_rate_limit,
        ));

    // 审计中间件位于最外层：只记录最终成功的写请求（被限流的 429 不会入库）
    let api_v1 = auth_routes
        .merge(business_routes)
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            audit_middleware,
        ))
        // 幂等中间件放在最外层：重放的响应直接短路返回，不会重复触发审计与业务逻辑
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            idempotency_middleware,
        ))
        // 指标中间件位于最外层：限流 429、幂等重放等所有 /api/v1 请求都会被计数
        .route_layer(middleware::from_fn(metrics::middleware));

    // 健康检查同样记录 HTTP 指标，便于告警面板观察探针状态
    let health_routes = Router::new()
        .route("/health/live", get(live))
        .route("/health/ready", get(ready))
        .route_layer(middleware::from_fn(metrics::middleware));

    Router::new()
        .merge(health_routes)
        // Prometheus 抓取端点：位于 /api/v1 之外，不受业务限流与鉴权影响
        .route("/metrics", get(metrics::handler))
        .nest("/api/v1", api_v1)
        .nest_service("/uploads", ServeDir::new(uploads_dir))
        // Swagger UI 与 OpenAPI JSON 导出（无需鉴权，仅只读文档）
        .merge(
            utoipa_swagger_ui::SwaggerUi::new("/swagger-ui")
                .url("/api-docs/openapi.json", crate::openapi::ApiDoc::openapi()),
        )
        // Router::layer 后添加的层位于更外层（先接触请求）：
        // 请求顺序：BodyLimit → Timeout → Compression → CORS → SetRequestId → PropagateRequestId → Trace → handler
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(make_request_span)
                .on_response(DefaultOnResponse::new().level(tracing::Level::INFO)),
        )
        .layer(PropagateRequestIdLayer::x_request_id())
        .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
        .layer(cors_layer(&state.config.cors.allowed_origins))
        .layer(CompressionLayer::new())
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(10),
        ))
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        // 安全响应头位于最外层：CORS 预检、404、限流 429 等所有响应都会带上
        .layer(middleware::from_fn_with_state(
            state.clone(),
            security::headers_middleware,
        ))
        .with_state(state)
}

/// 按配置构造 CORS 策略：白名单源 + 明确的方法 / 请求头 / 暴露头，避免 `Any` 的过度放开。
fn cors_layer(allowed_origins: &[String]) -> CorsLayer {
    let allow_origin = if allowed_origins.iter().any(|origin| origin.trim() == "*") {
        AllowOrigin::any()
    } else {
        let origins = allowed_origins
            .iter()
            .filter_map(|origin| HeaderValue::from_str(origin.trim()).ok())
            .collect::<Vec<_>>();
        AllowOrigin::list(origins)
    };

    CorsLayer::new()
        .allow_origin(allow_origin)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            HeaderName::from_static("idempotency-key"),
            HeaderName::from_static("x-request-id"),
        ])
        .expose_headers([
            HeaderName::from_static("x-request-id"),
            HeaderName::from_static("x-ratelimit-limit"),
            HeaderName::from_static("x-ratelimit-remaining"),
            header::RETRY_AFTER,
            HeaderName::from_static("idempotent-replayed"),
        ])
        .max_age(Duration::from_secs(600))
}

/// 为每个请求创建 tracing span：解析入站 W3C `traceparent`，并把 OTel trace_id 记录为 span 字段，
/// JSON 日志中即可按 trace_id 检索同一条链路上的所有日志。
fn make_request_span(request: &Request<axum::body::Body>) -> tracing::Span {
    let method = request.method();
    let path = request.uri().path();
    let span = tracing::info_span!(
        "http_request",
        method = %method,
        path = %path,
        trace_id = tracing::field::Empty,
    );
    telemetry::apply_trace_parent(&span, request.headers());
    telemetry::record_trace_id(&span, request.headers());
    span
}

/// 存活探针：进程还在运行就返回 200（不检查外部依赖）。
#[utoipa::path(
    get,
    path = "/health/live",
    tag = "health",
    responses((status = 200, description = "服务存活（status / service / version / env）"))
)]
pub async fn live(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(json!({
        "status": "ok",
        "service": "bookhub",
        "version": env!("CARGO_PKG_VERSION"),
        "env": state.config.app.env,
    }))
}

/// 就绪探针：检查数据库与 Redis 连通性。任一失败返回 503，负载均衡应停止向该实例转发流量。
#[utoipa::path(
    get,
    path = "/health/ready",
    tag = "health",
    responses(
        (status = 200, description = "数据库与 Redis 均就绪"),
        (status = 503, description = "依赖不可用（checks 中标注 database / redis 状态）"),
    )
)]
pub async fn ready(State(state): State<AppState>) -> (StatusCode, Json<serde_json::Value>) {
    let db_ok = tokio::time::timeout(Duration::from_secs(2), db::ping(&state.db))
        .await
        .is_ok_and(|result| result.is_ok());
    let redis_ok = tokio::time::timeout(Duration::from_secs(2), cache::ping(&state.redis))
        .await
        .is_ok_and(|result| result.is_ok());

    let checks = json!({
        "database": if db_ok { "ok" } else { "error" },
        "redis": if redis_ok { "ok" } else { "error" },
    });
    if db_ok && redis_ok {
        (
            StatusCode::OK,
            Json(json!({ "status": "ok", "checks": checks })),
        )
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "status": "unavailable", "checks": checks })),
        )
    }
}
