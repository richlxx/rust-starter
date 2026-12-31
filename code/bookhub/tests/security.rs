//! 安全加固测试：安全响应头、CORS 白名单与预检行为。
//! （登录计时侧防护的 HTTP 表现由既有 `tests/users.rs` / `tests/errors.rs` 保证错误码一致。）

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use bookhub::build_router;
use common::test_state;
use tower::ServiceExt;

#[tokio::test]
async fn security_headers_are_added_to_responses() {
    let state = test_state().await;

    let response = build_router(state.clone())
        .oneshot(
            Request::builder()
                .uri("/health/live")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers();
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert_eq!(headers["x-frame-options"], "DENY");
    assert_eq!(headers["referrer-policy"], "no-referrer");
    assert!(
        headers["permissions-policy"]
            .to_str()
            .unwrap()
            .contains("camera=()"),
        "缺少 Permissions-Policy 限制"
    );
    assert_eq!(
        headers["content-security-policy"],
        "default-src 'none'; frame-ancestors 'none'; base-uri 'none'"
    );
    // 开发环境不发送 HSTS（避免本地 http://localhost 被浏览器强制升级）
    assert!(headers.get("strict-transport-security").is_none());

    // 404（未匹配路由）同样经过最外层安全中间件
    let not_found = build_router(state.clone())
        .oneshot(
            Request::builder()
                .uri("/not-exist")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(not_found.status(), StatusCode::NOT_FOUND);
    assert_eq!(not_found.headers()["x-content-type-options"], "nosniff");
    assert_eq!(not_found.headers()["x-frame-options"], "DENY");
}

#[tokio::test]
async fn swagger_ui_gets_relaxed_csp_but_still_has_security_headers() {
    let state = test_state().await;
    let response = build_router(state)
        .oneshot(
            Request::builder()
                .uri("/swagger-ui/")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let csp = response.headers()["content-security-policy"]
        .to_str()
        .unwrap();
    assert!(
        csp.contains("'unsafe-inline'"),
        "Swagger UI 需要内联脚本，应使用放宽 CSP: {csp}"
    );
    assert!(csp.contains("frame-ancestors 'none'"));
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
}

#[tokio::test]
async fn production_env_adds_hsts_header() {
    let mut config = common::load_test_config();
    config.app.env = "prod".into();
    let state = common::test_state_with_config(
        sqlx::postgres::PgPoolOptions::new()
            .connect_lazy(&config.database.url)
            .unwrap(),
        config,
    )
    .await;

    let response = build_router(state)
        .oneshot(
            Request::builder()
                .uri("/health/live")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["strict-transport-security"],
        "max-age=31536000; includeSubDomains"
    );
}

#[tokio::test]
async fn cors_allows_configured_origin_and_rejects_unknown_origin() {
    let state = test_state().await;
    let router = build_router(state);

    // 预检请求：白名单源被允许
    let preflight = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::OPTIONS)
                .uri("/api/v1/books")
                .header(header::ORIGIN, "http://localhost:5173")
                .header("access-control-request-method", "POST")
                .header(
                    "access-control-request-headers",
                    "authorization,content-type,idempotency-key",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        preflight.status().is_success(),
        "预检应为 2xx，实际 {}",
        preflight.status()
    );
    assert_eq!(
        preflight.headers()["access-control-allow-origin"],
        "http://localhost:5173"
    );
    let allowed_methods = preflight.headers()["access-control-allow-methods"]
        .to_str()
        .unwrap();
    assert!(
        allowed_methods.contains("POST"),
        "预检应允许 POST: {allowed_methods}"
    );
    assert!(
        !allowed_methods.contains("TRACE"),
        "不应允许 TRACE 等危险方法: {allowed_methods}"
    );

    // 预检请求：非白名单源不返回 Allow-Origin
    let rejected = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::OPTIONS)
                .uri("/api/v1/books")
                .header(header::ORIGIN, "https://evil.example.com")
                .header("access-control-request-method", "POST")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        rejected
            .headers()
            .get("access-control-allow-origin")
            .is_none(),
        "非白名单 Origin 不应获得 Access-Control-Allow-Origin"
    );

    // 实际请求：白名单源返回 Allow-Origin 与 Expose-Headers
    let response = router
        .oneshot(
            Request::builder()
                .uri("/health/live")
                .header(header::ORIGIN, "http://localhost:3000")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["access-control-allow-origin"],
        "http://localhost:3000"
    );
    let expose = response.headers()["access-control-expose-headers"]
        .to_str()
        .unwrap();
    assert!(
        expose.contains("x-request-id"),
        "应暴露 x-request-id: {expose}"
    );
    assert!(
        expose.contains("x-ratelimit-limit"),
        "应暴露限流头: {expose}"
    );
}
