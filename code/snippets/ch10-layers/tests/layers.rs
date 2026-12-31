use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use ch10_layers::{AppState, app};
use tower::ServiceExt;

async fn send(request: Request<Body>) -> Response {
    app(AppState::new("secret-key"))
        .oneshot(request)
        .await
        .unwrap()
}

async fn json_body(response: Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn public_route_gets_request_id_and_powered_by_headers() {
    let response = send(Request::builder().uri("/info").body(Body::empty()).unwrap()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-powered-by"], "bookhub-ch10");
    let request_id = response
        .headers()
        .get("x-request-id")
        .expect("缺少 x-request-id 响应头");
    assert_eq!(request_id.to_str().unwrap().len(), 36); // UUID 格式
}

#[tokio::test]
async fn incoming_request_id_is_propagated_to_response() {
    let response = send(
        Request::builder()
            .uri("/health")
            .header("x-request-id", "req-abc-123")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-request-id"], "req-abc-123");
}

#[tokio::test]
async fn protected_route_requires_api_key() {
    let unauthorized = send(
        Request::builder()
            .uri("/secret")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_body(unauthorized).await["error"]["code"],
        "UNAUTHORIZED"
    );

    let wrong = send(
        Request::builder()
            .uri("/secret")
            .header("x-api-key", "nope")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

    let ok = send(
        Request::builder()
            .uri("/secret")
            .header("x-api-key", "secret-key")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(ok.status(), StatusCode::OK);
    assert_eq!(
        json_body(ok).await["secret"],
        "只有带上正确 x-api-key 才能看到"
    );
}

#[tokio::test]
async fn cors_preflight_is_answered() {
    let response = send(
        Request::builder()
            .method("OPTIONS")
            .uri("/info")
            .header(header::ORIGIN, "http://localhost:5173")
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(response.status().is_success());
    assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
}

#[tokio::test]
async fn compression_layer_does_not_break_normal_requests() {
    let response = send(
        Request::builder()
            .uri("/info")
            .header(header::ACCEPT_ENCODING, "gzip")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}
