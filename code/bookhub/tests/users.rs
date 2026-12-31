mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use bookhub::build_router;
use bookhub::state::AppState;
use common::test_state_with;
use sqlx::PgPool;
use tower::ServiceExt;

async fn send(state: &AppState, method: Method, uri: &str, body: serde_json::Value) -> Response {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    build_router(state.clone()).oneshot(request).await.unwrap()
}

async fn json_body(response: Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn register_body(username: &str, email: &str, password: &str) -> serde_json::Value {
    serde_json::json!({ "username": username, "email": email, "password": password })
}

#[sqlx::test]
async fn register_creates_user_and_hashes_password(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let response = send(
        &state,
        Method::POST,
        "/api/v1/auth/register",
        register_body("Alice", "Alice@Example.com", "correct horse battery"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);

    let body = json_body(response).await;
    assert_eq!(body["username"], "alice");
    assert_eq!(body["email"], "alice@example.com");
    assert_eq!(body["role"], "member");
    assert_eq!(body["status"], "active");
    assert!(
        body.get("password_hash").is_none(),
        "响应绝不能包含密码哈希"
    );
    assert!(body.get("password").is_none());

    // 数据库中保存的是 Argon2 PHC 字符串，而不是明文
    let stored: String =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE username = 'alice'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(stored.starts_with("$argon2id$"), "实际存储: {stored}");
    assert!(!stored.contains("correct horse battery"));
}

#[sqlx::test]
async fn register_rejects_duplicate_username_or_email(pool: PgPool) {
    let state = test_state_with(pool).await;
    let first = send(
        &state,
        Method::POST,
        "/api/v1/auth/register",
        register_body("alice", "alice@example.com", "password123"),
    )
    .await;
    assert_eq!(first.status(), StatusCode::CREATED);

    let dup_username = send(
        &state,
        Method::POST,
        "/api/v1/auth/register",
        register_body("ALICE", "other@example.com", "password123"),
    )
    .await;
    assert_eq!(dup_username.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(dup_username).await["error"]["code"],
        "USERNAME_TAKEN"
    );

    let dup_email = send(
        &state,
        Method::POST,
        "/api/v1/auth/register",
        register_body("bob", "ALICE@example.com", "password123"),
    )
    .await;
    assert_eq!(dup_email.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(dup_email).await["error"]["code"], "EMAIL_TAKEN");
}

#[sqlx::test]
async fn register_returns_field_level_validation_details(pool: PgPool) {
    let state = test_state_with(pool).await;
    let response = send(
        &state,
        Method::POST,
        "/api/v1/auth/register",
        register_body("ab", "not-an-email", "short"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = json_body(response).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
    assert!(body["error"]["details"]["username"].is_array());
    assert!(body["error"]["details"]["email"].is_array());
    assert!(body["error"]["details"]["password"].is_array());
}

#[sqlx::test]
async fn register_rejects_invalid_username_characters(pool: PgPool) {
    let state = test_state_with(pool).await;
    let response = send(
        &state,
        Method::POST,
        "/api/v1/auth/register",
        register_body("bad name!", "bad@example.com", "password123"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(response).await["error"]["code"],
        "INVALID_USERNAME"
    );
}

#[sqlx::test]
async fn login_succeeds_with_username_or_email(pool: PgPool) {
    let state = test_state_with(pool).await;
    let created = send(
        &state,
        Method::POST,
        "/api/v1/auth/register",
        register_body("alice", "alice@example.com", "password123"),
    )
    .await;
    assert_eq!(created.status(), StatusCode::CREATED);

    let by_username = send(
        &state,
        Method::POST,
        "/api/v1/auth/login",
        serde_json::json!({ "identifier": "Alice", "password": "password123" }),
    )
    .await;
    assert_eq!(by_username.status(), StatusCode::OK);
    let body = json_body(by_username).await;
    assert_eq!(body["user"]["username"], "alice");
    assert_eq!(body["token_type"], "Bearer");
    assert!(body["access_token"].is_string());
    assert!(body["refresh_token"].is_string());

    let by_email = send(
        &state,
        Method::POST,
        "/api/v1/auth/login",
        serde_json::json!({ "identifier": "ALICE@example.com", "password": "password123" }),
    )
    .await;
    assert_eq!(by_email.status(), StatusCode::OK);
    assert_eq!(json_body(by_email).await["user"]["username"], "alice");
}

#[sqlx::test]
async fn login_fails_with_same_error_for_unknown_user_or_wrong_password(pool: PgPool) {
    let state = test_state_with(pool).await;
    send(
        &state,
        Method::POST,
        "/api/v1/auth/register",
        register_body("alice", "alice@example.com", "password123"),
    )
    .await;

    let wrong_password = send(
        &state,
        Method::POST,
        "/api/v1/auth/login",
        serde_json::json!({ "identifier": "alice", "password": "wrong-password" }),
    )
    .await;
    assert_eq!(wrong_password.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_body(wrong_password).await["error"]["code"],
        "INVALID_CREDENTIALS"
    );

    let unknown_user = send(
        &state,
        Method::POST,
        "/api/v1/auth/login",
        serde_json::json!({ "identifier": "nobody", "password": "password123" }),
    )
    .await;
    assert_eq!(unknown_user.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_body(unknown_user).await["error"]["code"],
        "INVALID_CREDENTIALS"
    );
}

#[sqlx::test]
async fn disabled_user_cannot_login(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    send(
        &state,
        Method::POST,
        "/api/v1/auth/register",
        register_body("alice", "alice@example.com", "password123"),
    )
    .await;
    sqlx::query("UPDATE users SET status = 'disabled' WHERE username = 'alice'")
        .execute(&pool)
        .await
        .unwrap();

    let response = send(
        &state,
        Method::POST,
        "/api/v1/auth/login",
        serde_json::json!({ "identifier": "alice", "password": "password123" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_body(response).await["error"]["code"], "USER_DISABLED");
}
