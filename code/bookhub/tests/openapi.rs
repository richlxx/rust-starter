mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use bookhub::build_router;
use common::test_state;
use tower::ServiceExt;

#[tokio::test]
async fn openapi_document_lists_all_endpoints_and_schemas() {
    let response = build_router(test_state().await)
        .oneshot(
            Request::builder()
                .uri("/api-docs/openapi.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert!(
        content_type.starts_with("application/json"),
        "content-type={content_type}"
    );

    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&bytes).expect("OpenAPI 必须是合法 JSON");

    // 基本信息与版本
    assert_eq!(doc["openapi"], "3.1.0");
    assert_eq!(doc["info"]["title"], "BookHub API");
    assert_eq!(doc["info"]["version"], "0.1.0");

    // 28 个唯一路径、42 个操作全部注册（同一路径上的多个方法合并在一个 Path Item 下）
    let paths = doc["paths"].as_object().expect("paths 应为对象");
    assert_eq!(
        paths.len(),
        28,
        "paths 数量不符: {:?}",
        paths.keys().collect::<Vec<_>>()
    );
    let operation_count: usize = paths
        .values()
        .map(|item| {
            item.as_object()
                .unwrap()
                .keys()
                .filter(|key| matches!(key.as_str(), "get" | "post" | "put" | "patch" | "delete"))
                .count()
        })
        .sum();
    assert_eq!(operation_count, 42, "OpenAPI 操作总数不符");
    for expected in [
        "/health/live",
        "/health/ready",
        "/api/v1/auth/register",
        "/api/v1/auth/login",
        "/api/v1/users/me",
        "/api/v1/books",
        "/api/v1/books/hot",
        "/api/v1/books/{id}",
        "/api/v1/books/{book_id}/copies",
        "/api/v1/books/{book_id}/reviews",
        "/api/v1/loans",
        "/api/v1/loans/{id}/return",
        "/api/v1/loans/{id}/renew",
        "/api/v1/users/me/loans",
        "/api/v1/reservations",
        "/api/v1/reservations/{id}/cancel",
        "/api/v1/admin/audit-logs",
        "/api/v1/admin/stats/overview",
    ] {
        assert!(paths.contains_key(expected), "缺少路径 {expected}");
    }

    // 借书接口：声明了 Idempotency-Key 请求头与 Bearer 鉴权
    let borrow = &paths["/api/v1/loans"]["post"];
    assert!(
        borrow["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "Idempotency-Key" && p["in"] == "header")
    );
    assert!(borrow["security"].to_string().contains("bearer_auth"));

    // 响应组件与安全方案
    let schemas = doc["components"]["schemas"]
        .as_object()
        .expect("components.schemas 应为对象");
    for name in [
        "BookResponse",
        "LoanResponse",
        "ErrorResponse",
        "RegisterRequest",
        "StatsOverviewResponse",
        "RealtimeStats",
        "DailyStatsResponse",
    ] {
        assert!(schemas.contains_key(name), "缺少 schema {name}");
    }
    assert!(
        schemas.keys().any(|k| k.starts_with("PageResponse")),
        "缺少分页泛型 schema，现有 keys: {:?}",
        schemas.keys().collect::<Vec<_>>()
    );
    assert_eq!(
        doc["components"]["securitySchemes"]["bearer_auth"]["scheme"],
        "bearer"
    );
    assert_eq!(
        doc["components"]["securitySchemes"]["bearer_auth"]["bearerFormat"],
        "JWT"
    );

    // 评分约束等字段信息（validator 不与 ToSchema 自动同步，这里只验证核心字段存在）
    assert!(schemas["BookResponse"]["properties"]["available_copies"].is_object());
    assert!(schemas["ErrorResponse"]["properties"]["error"].is_object());
}

#[tokio::test]
async fn swagger_ui_is_served() {
    let response = build_router(test_state().await)
        .oneshot(
            Request::builder()
                .uri("/swagger-ui/")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert!(
        content_type.contains("text/html"),
        "content-type={content_type}"
    );
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let html = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
    assert!(
        html.contains("swagger"),
        "Swagger UI 页面应包含 swagger 字样"
    );
}

#[tokio::test]
async fn swagger_ui_assets_and_openapi_url_are_configured() {
    // 根路径不带斜杠时通常重定向到 /swagger-ui/
    let response = build_router(test_state().await)
        .oneshot(
            Request::builder()
                .uri("/swagger-ui")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        response.status().is_redirection() || response.status() == StatusCode::OK,
        "unexpected status {}",
        response.status()
    );

    // Swagger UI 初始化的 JS 配置里指向 /api-docs/openapi.json
    let response = build_router(test_state().await)
        .oneshot(
            Request::builder()
                .uri("/swagger-ui/swagger-initializer.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let js = String::from_utf8_lossy(&bytes);
    assert!(
        js.contains("/api-docs/openapi.json"),
        "swagger-initializer.js 应指向 /api-docs/openapi.json"
    );
}
