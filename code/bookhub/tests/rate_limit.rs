mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use bookhub::build_router;
use bookhub::state::AppState;
use common::test_state_with_config;
use serde_json::json;
use sqlx::PgPool;
use std::time::Duration;
use tower::ServiceExt;

async fn send(state: &AppState, request: Request<Body>) -> Response {
    build_router(state.clone()).oneshot(request).await.unwrap()
}

fn json_request(
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: serde_json::Value,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    builder.body(Body::from(body.to_string())).unwrap()
}

fn get_request(uri: &str, token: Option<&str>, forwarded_for: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(ip) = forwarded_for {
        builder = builder.header("x-forwarded-for", ip);
    }
    builder.body(Body::empty()).unwrap()
}

async fn json_body(response: Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

/// 生成每次运行都不同的测试 IP，避免与其它用例或上一次运行共享同一个限流桶（Redis 跨测试共享）。
fn unique_ip() -> String {
    let bytes = *uuid::Uuid::new_v4().as_bytes();
    format!("10.{}.{}.{}", bytes[0], bytes[1], bytes[2])
}

async fn register_and_login(state: &AppState, username: &str) -> (String, String) {
    let email = format!("{username}@example.com");
    let registered = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/auth/register",
            None,
            json!({ "username": username, "email": email, "password": "password123" }),
        ),
    )
    .await;
    assert_eq!(registered.status(), StatusCode::CREATED);
    let login = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/auth/login",
            None,
            json!({ "identifier": username, "password": "password123" }),
        ),
    )
    .await;
    assert_eq!(login.status(), StatusCode::OK);
    let body = json_body(login).await;
    (
        body["access_token"].as_str().unwrap().to_owned(),
        body["user"]["id"].as_str().unwrap().to_owned(),
    )
}

#[sqlx::test]
async fn auth_routes_are_rate_limited_by_client_ip(pool: PgPool) {
    let mut config = common::load_test_config();
    config.rate_limit.auth_limit = 2;
    config.rate_limit.auth_window_secs = 1;
    config.rate_limit.api_limit = 1_000_000;
    let state = test_state_with_config(pool, config).await;

    let ip1 = unique_ip();
    let ip2 = unique_ip();

    // 用 /auth/refresh 测试认证路由限流：不触发 Argon2（登录失败现在会做占位校验，debug 构建下耗时较长且受机器影响）
    let login = |ip: String| {
        let state = state.clone();
        async move {
            let request = Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/refresh")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-forwarded-for", ip)
                .body(Body::from(
                    json!({ "refresh_token": "invalid-refresh-token" }).to_string(),
                ))
                .unwrap();
            let response = send(&state, request).await;
            (
                response.status(),
                response.headers().clone(),
                json_body(response).await,
            )
        }
    };

    // 同一 IP：前 2 次进入业务逻辑（凭证错误 401），第 3 次被限流
    let (status, _, _) = login(ip1.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, headers, _) = login(ip1.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(headers["x-ratelimit-limit"], "2");
    assert_eq!(headers["x-ratelimit-remaining"], "0");

    let (status, headers, body) = login(ip1.clone()).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "RATE_LIMITED");
    assert_eq!(headers["x-ratelimit-limit"], "2");
    assert_eq!(headers["x-ratelimit-remaining"], "0");
    let retry_after: u64 = headers["retry-after"].to_str().unwrap().parse().unwrap();
    assert!(
        (1..=1).contains(&retry_after),
        "窗口 1 秒，Retry-After 应为 1，实际 {retry_after}"
    );

    // 另一个 IP 不受影响
    let (status, _, _) = login(ip2).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 等窗口滑过：原 IP 恢复额度（滑动窗口内旧记录被 Lua 脚本清理）
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    let (status, headers, _) = login(ip1).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(headers["x-ratelimit-remaining"], "1");
}

#[sqlx::test]
async fn api_routes_are_rate_limited_per_user(pool: PgPool) {
    let mut config = common::load_test_config();
    config.rate_limit.auth_limit = 1_000_000;
    config.rate_limit.api_limit = 3;
    config.rate_limit.api_window_secs = 60;
    let state = test_state_with_config(pool, config).await;

    let (alice_token, alice_id) = register_and_login(&state, "alice").await;
    let (bob_token, _) = register_and_login(&state, "bob").await;

    // alice：3 次成功，每次剩余额度递减
    for expected_remaining in ["2", "1", "0"] {
        let response = send(
            &state,
            get_request("/api/v1/users/me", Some(&alice_token), None),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["x-ratelimit-limit"], "3");
        assert_eq!(
            response.headers()["x-ratelimit-remaining"],
            expected_remaining
        );
    }
    let limited = send(
        &state,
        get_request("/api/v1/users/me", Some(&alice_token), None),
    )
    .await;
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(json_body(limited).await["error"]["code"], "RATE_LIMITED");
    let limited = send(
        &state,
        get_request("/api/v1/users/me", Some(&alice_token), None),
    )
    .await;
    assert!(limited.headers().contains_key("retry-after"));
    assert_eq!(limited.headers()["x-ratelimit-remaining"], "0");

    // bob 是独立身份，不受 alice 影响
    let bob_response = send(
        &state,
        get_request("/api/v1/users/me", Some(&bob_token), None),
    )
    .await;
    assert_eq!(bob_response.status(), StatusCode::OK);
    assert_eq!(bob_response.headers()["x-ratelimit-remaining"], "2");

    // Redis 中存在 alice 的限流 key，且带过期时间
    let key = format!("bookhub:ratelimit:api:user:{alice_id}");
    let mut conn = state.redis.clone();
    let ttl: i64 = redis::cmd("TTL")
        .arg(&key)
        .query_async(&mut conn)
        .await
        .unwrap();
    assert!(
        ttl > 0 && ttl <= 60,
        "限流 key 应带不超过窗口的 TTL，实际 {ttl}"
    );

    // 未登录请求按 IP 限流：使用独立 IP，同样只有 3 次额度
    let anon_ip = unique_ip();
    for _ in 0..3 {
        let response = send(&state, get_request("/api/v1/books", None, Some(&anon_ip))).await;
        assert_eq!(response.status(), StatusCode::OK);
    }
    let limited = send(&state, get_request("/api/v1/books", None, Some(&anon_ip))).await;
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);

    // 换一个 X-Forwarded-For IP 则重新获得额度
    let other_ip = unique_ip();
    let other = send(&state, get_request("/api/v1/books", None, Some(&other_ip))).await;
    assert_eq!(other.status(), StatusCode::OK);
}
