//! 错误契约测试：所有业务错误都必须返回统一 JSON 信封
//! `{ "error": { "code", "message", "details" } }`，状态码与错误码符合约定。

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use bookhub::build_router;
use bookhub::state::AppState;
use common::test_state_with;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

async fn send(state: &AppState, request: Request<Body>) -> Response {
    build_router(state.clone()).oneshot(request).await.unwrap()
}

fn json_request(method: Method, uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn body_json(response: Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

async fn assert_error(
    state: &AppState,
    request: Request<Body>,
    expected_status: StatusCode,
    expected_code: &str,
) -> Value {
    let response = send(state, request).await;
    assert_eq!(response.status(), expected_status);
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert!(
        content_type.starts_with("application/json"),
        "错误响应应为 JSON，实际 {content_type}"
    );

    let body = body_json(response).await;
    let error = body
        .get("error")
        .and_then(Value::as_object)
        .expect("缺少 error 对象");
    assert_eq!(
        error.get("code").and_then(Value::as_str),
        Some(expected_code)
    );
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(!message.is_empty(), "错误 message 不应为空");
    assert!(
        error.contains_key("details"),
        "错误信封必须包含 details 字段（可为 null）"
    );
    body
}

#[sqlx::test]
async fn validation_error_has_structured_details(pool: PgPool) {
    let state = test_state_with(pool).await;

    let body = assert_error(
        &state,
        json_request(
            Method::POST,
            "/api/v1/auth/register",
            json!({ "username": "a", "email": "not-an-email", "password": "123" }),
        ),
        StatusCode::BAD_REQUEST,
        "VALIDATION_ERROR",
    )
    .await;
    let details = body["error"]["details"]
        .as_object()
        .expect("校验错误应提供 details");
    assert!(
        details.contains_key("password"),
        "details 应包含 password 字段错误"
    );
    assert!(
        details.contains_key("email"),
        "details 应包含 email 字段错误"
    );
}

#[sqlx::test]
async fn auth_errors_use_uniform_envelope(pool: PgPool) {
    let state = test_state_with(pool).await;

    // 缺少令牌
    let missing = Request::builder()
        .uri("/api/v1/users/me")
        .body(Body::empty())
        .unwrap();
    assert_error(&state, missing, StatusCode::UNAUTHORIZED, "MISSING_TOKEN").await;

    // 错误凭据：不区分用户不存在与密码错误
    assert_error(
        &state,
        json_request(
            Method::POST,
            "/api/v1/auth/login",
            json!({ "identifier": "nobody", "password": "wrong-password" }),
        ),
        StatusCode::UNAUTHORIZED,
        "INVALID_CREDENTIALS",
    )
    .await;
}

#[sqlx::test]
async fn resource_errors_and_conflicts_use_uniform_envelope(pool: PgPool) {
    let state = test_state_with(pool).await;

    // 404 统一错误码 NOT_FOUND
    assert_error(
        &state,
        Request::builder()
            .uri(format!("/api/v1/books/{}", uuid::Uuid::now_v7()))
            .body(Body::empty())
            .unwrap(),
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
    )
    .await;

    // 重复注册 → 409 USERNAME_TAKEN
    let register = json!({ "username": "contract_user", "email": "contract@example.com", "password": "password123" });
    let first = send(
        &state,
        json_request(Method::POST, "/api/v1/auth/register", register.clone()),
    )
    .await;
    assert_eq!(first.status(), StatusCode::CREATED);
    assert_error(
        &state,
        json_request(Method::POST, "/api/v1/auth/register", register),
        StatusCode::CONFLICT,
        "USERNAME_TAKEN",
    )
    .await;
}

#[sqlx::test]
async fn forbidden_admin_route_uses_uniform_envelope(pool: PgPool) {
    let state = test_state_with(pool).await;

    let registered = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/auth/register",
            json!({ "username": "plain_user", "email": "plain@example.com", "password": "password123" }),
        ),
    )
    .await;
    assert_eq!(registered.status(), StatusCode::CREATED);
    let login = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/auth/login",
            json!({ "identifier": "plain_user", "password": "password123" }),
        ),
    )
    .await;
    let token = body_json(login).await["access_token"]
        .as_str()
        .unwrap()
        .to_owned();

    assert_error(
        &state,
        Request::builder()
            .uri("/api/v1/admin/audit-logs")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
        StatusCode::FORBIDDEN,
        "FORBIDDEN",
    )
    .await;
}
