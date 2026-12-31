use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use ch07_hello::app;
use tower::ServiceExt;

async fn get_text(uri: &str) -> (StatusCode, String) {
    let response = app()
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn root_returns_plain_text() {
    let (status, body) = get_text("/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("BookHub"));
}

#[tokio::test]
async fn health_returns_json() {
    let response = app()
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["status"], "ok");
}

#[tokio::test]
async fn hello_extracts_path_parameter() {
    let response = app()
        .oneshot(
            Request::builder()
                .uri("/hello/Rust")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["message"], "你好，Rust！");
}

#[tokio::test]
async fn teapot_returns_status_and_body() {
    let (status, body) = get_text("/teapot").await;
    assert_eq!(status, StatusCode::IM_A_TEAPOT);
    assert_eq!(body, "I'm a teapot");
}

#[tokio::test]
async fn unknown_route_returns_404() {
    let (status, _) = get_text("/nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
