mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use bookhub::build_router;
use common::{test_state, test_state_with};
use sqlx::PgPool;
use tower::ServiceExt;

async fn json_body(response: axum::response::Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn live_health_check_returns_ok() {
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
    let json = json_body(response).await;
    assert_eq!(json["status"], "ok");
    assert_eq!(json["service"], "bookhub");
    assert_eq!(json["env"], "dev");
}

#[sqlx::test]
async fn ready_returns_ok_when_dependencies_are_up(pool: PgPool) {
    let response = build_router(test_state_with(pool).await)
        .oneshot(
            Request::builder()
                .uri("/health/ready")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let json = json_body(response).await;
    assert_eq!(json["status"], "ok");
    assert_eq!(json["checks"]["database"], "ok");
    assert_eq!(json["checks"]["redis"], "ok");
}

#[tokio::test]
async fn ready_returns_503_when_database_is_unreachable() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .acquire_timeout(std::time::Duration::from_millis(200))
        .connect_lazy("postgres://bookhub:bookhub@127.0.0.1:1/bookhub")
        .unwrap();
    let response = build_router(test_state_with(pool).await)
        .oneshot(
            Request::builder()
                .uri("/health/ready")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let json = json_body(response).await;
    assert_eq!(json["status"], "unavailable");
    assert_eq!(json["checks"]["database"], "error");
    assert_eq!(json["checks"]["redis"], "ok");
}
