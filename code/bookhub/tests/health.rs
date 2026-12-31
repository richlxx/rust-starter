mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use bookhub::build_router;
use common::test_state;
use tower::ServiceExt;

#[tokio::test]
async fn live_health_check_returns_ok() {
    let response = build_router(test_state())
        .oneshot(Request::builder().uri("/health/live").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["status"], "ok");
    assert_eq!(json["service"], "bookhub");
    assert_eq!(json["env"], "dev");
}
