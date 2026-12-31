mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use bookhub::build_router;
use common::test_state;
use tower::ServiceExt;

#[tokio::test]
async fn response_includes_generated_request_id() {
    let response = build_router(test_state().await)
        .oneshot(
            Request::builder()
                .uri("/health/live")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let request_id = response
        .headers()
        .get("x-request-id")
        .expect("缺少 x-request-id 响应头");
    assert_eq!(request_id.to_str().unwrap().len(), 36); // UUID 格式
}

#[tokio::test]
async fn incoming_request_id_is_propagated() {
    let response = build_router(test_state().await)
        .oneshot(
            Request::builder()
                .uri("/health/live")
                .header("x-request-id", "req-test-1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-request-id"], "req-test-1");
}
