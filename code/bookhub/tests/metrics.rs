mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use bookhub::build_router;
use bookhub::state::AppState;
use common::test_state_with;
use serde_json::json;
use sqlx::PgPool;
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

fn get_request(uri: &str, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    builder.body(Body::empty()).unwrap()
}

async fn body_text(response: Response) -> String {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

async fn body_json(response: Response) -> serde_json::Value {
    serde_json::from_str(&body_text(response).await).unwrap()
}

async fn metrics_text(state: &AppState) -> String {
    let response = send(state, get_request("/metrics", None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert!(
        content_type.starts_with("text/plain"),
        "期望 Prometheus 文本格式，实际 Content-Type={content_type}"
    );
    body_text(response).await
}

fn metric_value(metrics: &str, name: &str) -> u64 {
    metrics
        .lines()
        .find_map(|line| {
            let mut parts = line.split_whitespace();
            if parts.next() == Some(name)
                && let Some(value) = parts.next()
            {
                return value.parse().ok();
            }
            None
        })
        .unwrap_or(0)
}

async fn register_and_login(state: &AppState, username: &str) -> String {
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
    body_json(login).await["access_token"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[sqlx::test]
async fn metrics_endpoint_reports_http_metrics_with_route_template(pool: PgPool) {
    let state = test_state_with(pool).await;
    let book_id = uuid::Uuid::now_v7();

    // 触发一次业务路由请求（图书不存在 → 404）
    let response = send(
        &state,
        get_request(&format!("/api/v1/books/{book_id}"), None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // 触发一次健康检查请求
    let live = send(&state, get_request("/health/live", None)).await;
    assert_eq!(live.status(), StatusCode::OK);

    let metrics = metrics_text(&state).await;
    assert!(metrics.contains("# HELP bookhub_http_requests_total"));
    assert!(metrics.contains(
        "bookhub_http_requests_total{method=\"GET\",path=\"/api/v1/books/{id}\",status=\"404\"}"
    ));
    assert!(metrics.contains(
        "bookhub_http_request_duration_seconds_bucket{method=\"GET\",path=\"/api/v1/books/{id}\",le=\"+Inf\"}"
    ));
    assert!(metrics.contains(
        "bookhub_http_requests_total{method=\"GET\",path=\"/health/live\",status=\"200\"}"
    ));

    // path 标签必须是路由模板而非原始 URI，否则每本书的 UUID 都会生成一条新时间序列
    assert!(
        !metrics.contains(&book_id.to_string()),
        "原始 UUID 不应出现在 Prometheus 标签中"
    );
}

#[sqlx::test]
async fn borrow_and_return_update_business_metrics(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;

    // 管理员：注册后直接改库提权，再登录
    let _ = register_and_login(&state, "admin").await;
    sqlx::query("UPDATE users SET role = 'admin' WHERE username = 'admin'")
        .execute(&pool)
        .await
        .unwrap();
    let login = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/auth/login",
            None,
            json!({ "identifier": "admin", "password": "password123" }),
        ),
    )
    .await;
    let admin = body_json(login).await["access_token"]
        .as_str()
        .unwrap()
        .to_owned();

    let author = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/authors",
            Some(&admin),
            json!({ "name": "Metrics Author" }),
        ),
    )
    .await;
    let author_id = body_json(author).await["id"].as_str().unwrap().to_owned();
    let book = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/books",
            Some(&admin),
            json!({ "title": "Observability in Practice", "author_id": author_id }),
        ),
    )
    .await;
    let book_id = body_json(book).await["id"].as_str().unwrap().to_owned();
    let barcode = format!("METRICS-{}", uuid::Uuid::now_v7().simple());
    let copy = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{book_id}/copies"),
            Some(&admin),
            json!({ "barcode": barcode }),
        ),
    )
    .await;
    assert_eq!(copy.status(), StatusCode::CREATED);

    let before = metrics_text(&state).await;
    let created_before = metric_value(&before, "bookhub_loans_created_total");
    let returned_before = metric_value(&before, "bookhub_loans_returned_total");

    let member = register_and_login(&state, "metrics_member").await;
    let borrowed = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/loans",
            Some(&member),
            json!({ "book_id": book_id }),
        ),
    )
    .await;
    assert_eq!(borrowed.status(), StatusCode::CREATED);
    let loan_id = body_json(borrowed).await["id"].as_str().unwrap().to_owned();

    let after_borrow = metrics_text(&state).await;
    assert_eq!(
        metric_value(&after_borrow, "bookhub_loans_created_total"),
        created_before + 1
    );

    let returned = send(
        &state,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/loans/{loan_id}/return"))
            .header(header::AUTHORIZATION, format!("Bearer {member}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(returned.status(), StatusCode::OK);

    let after_return = metrics_text(&state).await;
    assert_eq!(
        metric_value(&after_return, "bookhub_loans_returned_total"),
        returned_before + 1
    );
}
