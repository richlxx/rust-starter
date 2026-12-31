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

async fn json_body(response: Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

/// 注册并登录，返回 (access_token, user_id)。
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

async fn admin_token(state: &AppState, pool: &PgPool) -> (String, String) {
    let _ = register_and_login(state, "admin").await;
    sqlx::query("UPDATE users SET role = 'admin' WHERE username = 'admin'")
        .execute(pool)
        .await
        .unwrap();
    let login = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/auth/login",
            None,
            json!({ "identifier": "admin", "password": "password123" }),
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

async fn audit_logs(state: &AppState, admin: &str, query: &str) -> serde_json::Value {
    let response = send(
        state,
        get_request(&format!("/api/v1/admin/audit-logs{query}"), Some(admin)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    json_body(response).await
}

#[sqlx::test]
async fn audit_records_successful_writes_and_admin_can_query(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let (admin, admin_id) = admin_token(&state, &pool).await;
    let (member, member_id) = register_and_login(&state, "alice").await;

    // 管理员创建作者：显式带 x-request-id，审计记录应保留该值
    let author_response = send(
        &state,
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/authors")
            .header(header::AUTHORIZATION, format!("Bearer {admin}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-request-id", "audit-req-001")
            .body(Body::from(json!({ "name": "Audit Author" }).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(author_response.status(), StatusCode::CREATED);
    let author_id = json_body(author_response).await["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 按资源类型过滤：authors 只有一条 POST 记录
    let authors = audit_logs(&state, &admin, "?resource_type=authors").await;
    assert_eq!(authors["total"], 1);
    let entry = &authors["items"][0];
    assert_eq!(entry["actor_id"], admin_id);
    assert_eq!(entry["actor_name"], "admin");
    assert_eq!(entry["action"], "POST authors");
    assert_eq!(entry["resource_type"], "authors");
    assert!(entry["resource_id"].is_null());
    assert_eq!(entry["detail"]["method"], "POST");
    assert_eq!(entry["detail"]["path"], "/api/v1/authors");
    assert_eq!(entry["detail"]["status"], 201);
    assert_eq!(entry["detail"]["request_id"], "audit-req-001");

    // 失败的写请求不产生审计记录（422 校验失败）
    let invalid = send(
        &state,
        json_request(Method::POST, "/api/v1/authors", Some(&admin), json!({})),
    )
    .await;
    assert!(!invalid.status().is_success());
    let authors_after = audit_logs(&state, &admin, "?resource_type=authors").await;
    assert_eq!(authors_after["total"], 1);

    // 准备图书与副本（管理员操作同样会被审计）
    let book = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/books",
            Some(&admin),
            json!({ "title": "Audited Book", "author_id": author_id }),
        ),
    )
    .await;
    assert_eq!(book.status(), StatusCode::CREATED);
    let book_id = json_body(book).await["id"].as_str().unwrap().to_owned();

    let copy = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{book_id}/copies"),
            Some(&admin),
            json!({ "barcode": "AUDIT-COPY-1" }),
        ),
    )
    .await;
    assert_eq!(copy.status(), StatusCode::CREATED);

    // 管理员更新图书：带 uuid 路径资源的 resource_id 被提取出来
    let update = send(
        &state,
        json_request(
            Method::PUT,
            &format!("/api/v1/books/{book_id}"),
            Some(&admin),
            json!({ "title": "Audited Book v2" }),
        ),
    )
    .await;
    assert_eq!(update.status(), StatusCode::OK);
    let put_books = audit_logs(&state, &admin, "?action=PUT%20books").await;
    assert_eq!(put_books["total"], 1);
    assert_eq!(put_books["items"][0]["resource_type"], "books");
    assert_eq!(put_books["items"][0]["resource_id"], book_id);

    // 普通读者借书：按登录用户身份记录
    let loan = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/loans",
            Some(&member),
            json!({ "book_id": book_id }),
        ),
    )
    .await;
    assert_eq!(loan.status(), StatusCode::CREATED);
    let loans = audit_logs(&state, &admin, "?resource_type=loans").await;
    assert_eq!(loans["total"], 1);
    assert_eq!(loans["items"][0]["actor_id"], member_id);
    assert_eq!(loans["items"][0]["actor_name"], "alice");
    assert_eq!(loans["items"][0]["action"], "POST loans");
    assert_eq!(loans["items"][0]["detail"]["status"], 201);

    // 失败的借阅（图书不存在 → 404）不产生审计
    let failed = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/loans",
            Some(&member),
            json!({ "book_id": uuid::Uuid::now_v7() }),
        ),
    )
    .await;
    assert_eq!(failed.status(), StatusCode::NOT_FOUND);
    let loans_after = audit_logs(&state, &admin, "?resource_type=loans").await;
    assert_eq!(loans_after["total"], 1);

    // 认证接口的写操作：未登录时记为 anonymous
    let auth_logs = audit_logs(&state, &admin, "?resource_type=auth").await;
    assert!(auth_logs["total"].as_i64().unwrap() >= 5);
    assert!(auth_logs["items"][0]["actor_id"].is_null());
    assert_eq!(auth_logs["items"][0]["actor_name"], "anonymous");
    assert_eq!(auth_logs["items"][0]["action"], "POST auth");

    // 分页参数
    let paged = audit_logs(&state, &admin, "?page=1&page_size=2").await;
    assert_eq!(paged["items"].as_array().unwrap().len(), 2);
    assert_eq!(paged["page"], 1);
    assert_eq!(paged["page_size"], 2);

    // 权限：普通用户 403，未登录 401
    let forbidden = send(
        &state,
        get_request("/api/v1/admin/audit-logs", Some(&member)),
    )
    .await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
    let anonymous = send(&state, get_request("/api/v1/admin/audit-logs", None)).await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
}
