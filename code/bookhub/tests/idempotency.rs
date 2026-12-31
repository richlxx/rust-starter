mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use bookhub::build_router;
use bookhub::state::AppState;
use bookhub::{cache, idempotency::payload_fingerprint};
use common::test_state_with;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

async fn send(state: &AppState, request: Request<Body>) -> Response {
    build_router(state.clone()).oneshot(request).await.unwrap()
}

fn borrow_request(token: &str, body: &str, idempotency_key: &str) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri("/api/v1/loans")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("idempotency-key", idempotency_key)
        .body(Body::from(body.to_owned()))
        .unwrap()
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

async fn register_and_login(state: &AppState, username: &str) -> (String, String) {
    let email = format!("{username}@example.com");
    let registered = send(
        state,
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/auth/register")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "username": username, "email": email, "password": "password123" })
                    .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(registered.status(), StatusCode::CREATED);
    let login = send(
        state,
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "identifier": username, "password": "password123" }).to_string(),
            ))
            .unwrap(),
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
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "identifier": "admin", "password": "password123" }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(login.status(), StatusCode::OK);
    let body = json_body(login).await;
    (
        body["access_token"].as_str().unwrap().to_owned(),
        body["user"]["id"].as_str().unwrap().to_owned(),
    )
}

async fn book_with_copies(
    state: &AppState,
    admin: &str,
    title: &str,
    copy_count: usize,
) -> (String, Vec<String>) {
    let author = send(
        state,
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/authors")
            .header(header::AUTHORIZATION, format!("Bearer {admin}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "name": format!("{title} 作者") }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(author.status(), StatusCode::CREATED);
    let author_id = json_body(author).await["id"].as_str().unwrap().to_owned();

    let book = send(
        state,
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/books")
            .header(header::AUTHORIZATION, format!("Bearer {admin}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "title": title, "author_id": author_id }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(book.status(), StatusCode::CREATED);
    let book_id = json_body(book).await["id"].as_str().unwrap().to_owned();

    let mut copy_ids = Vec::new();
    for i in 0..copy_count {
        let copy = send(
            state,
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/books/{book_id}/copies"))
                .header(header::AUTHORIZATION, format!("Bearer {admin}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "barcode": format!("IDEM-{}-{i}", uuid::Uuid::now_v7().simple()) })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(copy.status(), StatusCode::CREATED);
        copy_ids.push(json_body(copy).await["id"].as_str().unwrap().to_owned());
    }
    (book_id, copy_ids)
}

async fn audit_total(state: &AppState, admin: &str, resource_type: &str) -> i64 {
    let response = send(
        state,
        get_request(
            &format!("/api/v1/admin/audit-logs?resource_type={resource_type}"),
            Some(admin),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    json_body(response).await["total"].as_i64().unwrap()
}

#[sqlx::test]
async fn borrow_with_idempotency_key_replays_same_response(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let (admin, _) = admin_token(&state, &pool).await;
    let (book_id, _) = book_with_copies(&state, &admin, "Idempotent Book", 1).await;
    let (member, member_id) = register_and_login(&state, "alice").await;

    let body = json!({ "book_id": book_id }).to_string();
    let request = || borrow_request(&member, &body, "borrow-key-1");

    // 首次请求：正常借书 201
    let first = send(&state, request()).await;
    assert_eq!(first.status(), StatusCode::CREATED);
    assert!(!first.headers().contains_key("idempotent-replayed"));
    let first_body = json_body(first).await;
    let loan_id = first_body["id"].as_str().unwrap().to_owned();

    // 重试两次：原样重放同一个响应，带 Idempotent-Replayed 标头
    for _ in 0..2 {
        let replay = send(&state, request()).await;
        assert_eq!(replay.status(), StatusCode::CREATED);
        assert_eq!(replay.headers()["idempotent-replayed"], "true");
        assert_eq!(replay.headers()[header::CONTENT_TYPE], "application/json");
        let replay_body = json_body(replay).await;
        assert_eq!(replay_body, first_body);
        assert_eq!(replay_body["id"], loan_id);
    }

    // 数据库里只有一条借阅记录，副本也只被借出一次
    let loan_count: i64 = sqlx::query_scalar("SELECT count(*) FROM loans WHERE user_id = $1")
        .bind(member_id.parse::<uuid::Uuid>().unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(loan_count, 1);

    let book = json_body(
        send(
            &state,
            get_request(&format!("/api/v1/books/{book_id}"), None),
        )
        .await,
    )
    .await;
    assert_eq!(book["available_copies"], 0);

    // 审计只记录了首次真实执行的借书（重放被幂等中间件短路，不重复审计）
    assert_eq!(audit_total(&state, &admin, "loans").await, 1);
}

#[sqlx::test]
async fn same_key_with_different_payload_is_rejected(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let (admin, _) = admin_token(&state, &pool).await;
    let (book_a, _) = book_with_copies(&state, &admin, "Book A", 1).await;
    let (book_b, _) = book_with_copies(&state, &admin, "Book B", 1).await;
    let (alice, _) = register_and_login(&state, "alice").await;
    let (bob, _) = register_and_login(&state, "bob").await;

    let body_a = json!({ "book_id": book_a }).to_string();
    let body_b = json!({ "book_id": book_b }).to_string();

    let first = send(&state, borrow_request(&alice, &body_a, "k-reuse")).await;
    assert_eq!(first.status(), StatusCode::CREATED);

    // 同一用户、同一个 key、不同请求体 → 409 IDEMPOTENCY_KEY_REUSED
    let reused = send(&state, borrow_request(&alice, &body_b, "k-reuse")).await;
    assert_eq!(reused.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(reused).await["error"]["code"],
        "IDEMPOTENCY_KEY_REUSED"
    );
    let book = json_body(
        send(
            &state,
            get_request(&format!("/api/v1/books/{book_b}"), None),
        )
        .await,
    )
    .await;
    assert_eq!(book["available_copies"], 1);

    // 幂等 key 按用户隔离：bob 用同样的 key 字符串借另一本书是全新请求
    let bob_request = send(&state, borrow_request(&bob, &body_b, "k-reuse")).await;
    assert_eq!(bob_request.status(), StatusCode::CREATED);
    assert!(!bob_request.headers().contains_key("idempotent-replayed"));

    // 非法 key：包含空格、超长 → 400
    let bad_key = send(&state, borrow_request(&alice, &body_a, "bad key")).await;
    assert_eq!(bad_key.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(bad_key).await["error"]["code"],
        "INVALID_IDEMPOTENCY_KEY"
    );

    let long_key = "x".repeat(65);
    let too_long = send(&state, borrow_request(&alice, &body_a, &long_key)).await;
    assert_eq!(too_long.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(too_long).await["error"]["code"],
        "INVALID_IDEMPOTENCY_KEY"
    );
}

#[sqlx::test]
async fn failed_request_releases_key_for_retry(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let (admin, _) = admin_token(&state, &pool).await;
    let (book_id, _) = book_with_copies(&state, &admin, "No Copy Yet", 0).await;
    let (member, _) = register_and_login(&state, "alice").await;
    let body = json!({ "book_id": book_id }).to_string();

    // 没有副本 → 409，占位被释放
    let failed = send(&state, borrow_request(&member, &body, "k-retry")).await;
    assert_eq!(failed.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(failed).await["error"]["code"],
        "NO_AVAILABLE_COPY"
    );

    // 管理员补一个副本后，相同 key 重试应当真正执行并成功
    let copy = send(
        &state,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/books/{book_id}/copies"))
            .header(header::AUTHORIZATION, format!("Bearer {admin}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "barcode": "RETRY-COPY-1" }).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(copy.status(), StatusCode::CREATED);

    let retried = send(&state, borrow_request(&member, &body, "k-retry")).await;
    assert_eq!(retried.status(), StatusCode::CREATED);
    assert!(!retried.headers().contains_key("idempotent-replayed"));
}

#[sqlx::test]
async fn processing_key_returns_conflict_until_released(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let (admin, _) = admin_token(&state, &pool).await;
    let (book_id, _) = book_with_copies(&state, &admin, "In Flight Book", 1).await;
    let (member, member_id) = register_and_login(&state, "alice").await;
    let body = json!({ "book_id": book_id }).to_string();

    // 模拟另一个相同 key 的请求正持有 Processing 占位
    let redis_key = format!("bookhub:idempotency:user:{member_id}:POST:/api/v1/loans:busy-key");
    let processing = json!({
        "fingerprint": payload_fingerprint(body.as_bytes()),
        "state": { "kind": "processing" },
    })
    .to_string();
    cache::set_ex(&state.redis, &redis_key, &processing, 30)
        .await
        .unwrap();

    let busy = send(&state, borrow_request(&member, &body, "busy-key")).await;
    assert_eq!(busy.status(), StatusCode::CONFLICT);
    assert_eq!(busy.headers()["retry-after"], "1");
    assert_eq!(
        json_body(busy).await["error"]["code"],
        "IDEMPOTENCY_IN_PROGRESS"
    );

    // 占位期间没有产生借阅记录
    let loan_count: i64 = sqlx::query_scalar("SELECT count(*) FROM loans")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(loan_count, 0);

    // 模拟原请求超时释放占位后，客户端重试成功
    cache::del(&state.redis, &redis_key).await.unwrap();
    let retried = send(&state, borrow_request(&member, &body, "busy-key")).await;
    assert_eq!(retried.status(), StatusCode::CREATED);
}
