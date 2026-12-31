mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use bookhub::build_router;
use bookhub::state::AppState;
use common::test_state_with;
use sqlx::PgPool;
use tower::ServiceExt;

async fn send(state: &AppState, request: Request<Body>) -> Response {
    build_router(state.clone()).oneshot(request).await.unwrap()
}

fn json_request(method: Method, uri: &str, body: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn json_body(response: Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

async fn register_and_login(state: &AppState) -> serde_json::Value {
    let response = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/auth/register",
            serde_json::json!({
                "username": "alice",
                "email": "alice@example.com",
                "password": "password123"
            }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);

    let login = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/auth/login",
            serde_json::json!({ "identifier": "alice", "password": "password123" }),
        ),
    )
    .await;
    assert_eq!(login.status(), StatusCode::OK);
    json_body(login).await
}

#[sqlx::test]
async fn login_returns_access_and_refresh_tokens(pool: PgPool) {
    let state = test_state_with(pool).await;
    let tokens = register_and_login(&state).await;

    assert_eq!(tokens["token_type"], "Bearer");
    assert_eq!(tokens["expires_in"], 900);
    let access = tokens["access_token"].as_str().unwrap();
    assert_eq!(access.split('.').count(), 3, "JWT 应有三段");
    assert_eq!(tokens["refresh_token"].as_str().unwrap().len(), 64);
    assert_eq!(tokens["user"]["username"], "alice");
}

#[sqlx::test]
async fn me_requires_valid_bearer_token(pool: PgPool) {
    let state = test_state_with(pool).await;
    let tokens = register_and_login(&state).await;
    let access = tokens["access_token"].as_str().unwrap().to_string();

    let missing = send(
        &state,
        Request::builder()
            .uri("/api/v1/users/me")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_body(missing).await["error"]["code"], "MISSING_TOKEN");

    let garbage = send(
        &state,
        Request::builder()
            .uri("/api/v1/users/me")
            .header(header::AUTHORIZATION, "Bearer not-a-jwt")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(garbage.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_body(garbage).await["error"]["code"], "INVALID_TOKEN");

    // 篡改签名：尾部加一个字符
    let tampered = send(
        &state,
        Request::builder()
            .uri("/api/v1/users/me")
            .header(header::AUTHORIZATION, format!("Bearer {access}x"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(tampered.status(), StatusCode::UNAUTHORIZED);

    let ok = send(
        &state,
        Request::builder()
            .uri("/api/v1/users/me")
            .header(header::AUTHORIZATION, format!("Bearer {access}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(ok.status(), StatusCode::OK);
    let body = json_body(ok).await;
    assert_eq!(body["username"], "alice");
    assert!(body.get("password_hash").is_none());
}

#[sqlx::test]
async fn refresh_rotates_tokens_and_old_token_becomes_single_use(pool: PgPool) {
    let state = test_state_with(pool).await;
    let tokens = register_and_login(&state).await;
    let old_refresh = tokens["refresh_token"].as_str().unwrap().to_string();

    let refreshed = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/auth/refresh",
            serde_json::json!({ "refresh_token": old_refresh }),
        ),
    )
    .await;
    assert_eq!(refreshed.status(), StatusCode::OK);
    let new_tokens = json_body(refreshed).await;
    assert_ne!(new_tokens["refresh_token"].as_str().unwrap(), old_refresh);
    assert_eq!(new_tokens["user"]["username"], "alice");

    // 旧刷新令牌已被 GETDEL 原子消费，重放必然失败
    let replay = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/auth/refresh",
            serde_json::json!({ "refresh_token": old_refresh }),
        ),
    )
    .await;
    assert_eq!(replay.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_body(replay).await["error"]["code"],
        "INVALID_REFRESH_TOKEN"
    );
}

#[sqlx::test]
async fn logout_revokes_refresh_token(pool: PgPool) {
    let state = test_state_with(pool).await;
    let tokens = register_and_login(&state).await;
    let refresh = tokens["refresh_token"].as_str().unwrap().to_string();

    let logout = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/auth/logout",
            serde_json::json!({ "refresh_token": refresh }),
        ),
    )
    .await;
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);

    let refresh_after = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/auth/refresh",
            serde_json::json!({ "refresh_token": refresh }),
        ),
    )
    .await;
    assert_eq!(refresh_after.status(), StatusCode::UNAUTHORIZED);
}
