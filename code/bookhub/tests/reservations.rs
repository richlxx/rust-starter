mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use bookhub::build_router;
use bookhub::state::AppState;
use chrono::{DateTime, TimeDelta, Utc};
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

fn post_empty(uri: &str, token: &str) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

async fn json_body(response: Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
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
    json_body(login).await["access_token"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn admin_token(state: &AppState, pool: &PgPool) -> String {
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
    json_body(login).await["access_token"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn book_with_copies(state: &AppState, admin: &str, title: &str, copy_count: usize) -> String {
    let author = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/authors",
            Some(admin),
            json!({ "name": format!("{title} 作者") }),
        ),
    )
    .await;
    assert_eq!(author.status(), StatusCode::CREATED);
    let author_id = json_body(author).await["id"].as_str().unwrap().to_owned();

    let book = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/books",
            Some(admin),
            json!({ "title": title, "author_id": author_id }),
        ),
    )
    .await;
    assert_eq!(book.status(), StatusCode::CREATED);
    let book_id = json_body(book).await["id"].as_str().unwrap().to_owned();

    for i in 0..copy_count {
        let copy = send(
            state,
            json_request(
                Method::POST,
                &format!("/api/v1/books/{book_id}/copies"),
                Some(admin),
                json!({ "barcode": format!("BC-{}-{i}", uuid::Uuid::now_v7().simple()) }),
            ),
        )
        .await;
        assert_eq!(copy.status(), StatusCode::CREATED);
    }
    book_id
}

async fn borrow(state: &AppState, token: &str, book_id: &str) -> (StatusCode, serde_json::Value) {
    let response = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/loans",
            Some(token),
            json!({ "book_id": book_id }),
        ),
    )
    .await;
    (response.status(), json_body(response).await)
}

async fn reserve(state: &AppState, token: &str, book_id: &str) -> (StatusCode, serde_json::Value) {
    let response = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/reservations",
            Some(token),
            json!({ "book_id": book_id }),
        ),
    )
    .await;
    (response.status(), json_body(response).await)
}

async fn my_reservations(state: &AppState, token: &str, query: &str) -> serde_json::Value {
    json_body(
        send(
            state,
            get_request(
                &format!("/api/v1/users/me/reservations{query}"),
                Some(token),
            ),
        )
        .await,
    )
    .await
}

fn parse_ts(value: &serde_json::Value) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value.as_str().unwrap())
        .unwrap()
        .with_timezone(&Utc)
}

#[sqlx::test]
async fn reservation_queue_and_return_allocation(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let book_id = book_with_copies(&state, &admin, "Reserved Book", 1).await;
    let alice = register_and_login(&state, "alice").await;
    let bob = register_and_login(&state, "bob").await;
    let carol = register_and_login(&state, "carol").await;

    // alice 借走唯一副本
    let (status, loan) = borrow(&state, &alice, &book_id).await;
    assert_eq!(status, StatusCode::CREATED);
    let loan_id = loan["id"].as_str().unwrap().to_owned();

    // bob、carol 排队
    let (status, bob_res) = reserve(&state, &bob, &book_id).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(bob_res["status"], "waiting");
    assert_eq!(bob_res["queue_position"], 1);
    assert_eq!(bob_res["username"], "bob");
    assert_eq!(bob_res["book_title"], "Reserved Book");

    let (status, carol_res) = reserve(&state, &carol, &book_id).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(carol_res["queue_position"], 2);

    // 重复预约
    let (status, body) = reserve(&state, &bob, &book_id).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "ALREADY_RESERVED");

    // 正在借阅者无需预约
    let (status, body) = reserve(&state, &alice, &book_id).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "ALREADY_BORROWED");

    // 有人排队时不能续借
    let renew = send(
        &state,
        post_empty(&format!("/api/v1/loans/{loan_id}/renew"), &alice),
    )
    .await;
    assert_eq!(renew.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(renew).await["error"]["code"],
        "RESERVATION_EXISTS"
    );

    // 我的预约
    let mine = my_reservations(&state, &bob, "").await;
    assert_eq!(mine["total"], 1);
    assert_eq!(mine["items"][0]["status"], "waiting");
    assert_eq!(mine["items"][0]["queue_position"], 1);

    // 管理员队列视图
    let queue = json_body(
        send(
            &state,
            get_request(
                &format!("/api/v1/reservations?book_id={book_id}&status=waiting"),
                Some(&admin),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(queue["total"], 2);

    // alice 还书 → 队首 bob 提升为 ready，限期 3 天取书
    let returned = send(
        &state,
        post_empty(&format!("/api/v1/loans/{loan_id}/return"), &alice),
    )
    .await;
    assert_eq!(returned.status(), StatusCode::OK);

    let bob_mine = my_reservations(&state, &bob, "").await;
    assert_eq!(bob_mine["items"][0]["status"], "ready");
    assert!(bob_mine["items"][0]["queue_position"].is_null());
    let ready_at = parse_ts(&bob_mine["items"][0]["ready_at"]);
    let expires_at = parse_ts(&bob_mine["items"][0]["expires_at"]);
    assert_eq!(expires_at - ready_at, TimeDelta::days(3));

    // 非预约持有人 carol 不能借走被预留的副本
    let (status, body) = borrow(&state, &carol, &book_id).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "BOOK_RESERVED");

    // bob 借书 → 预约变为 fulfilled
    let (status, bob_loan) = borrow(&state, &bob, &book_id).await;
    assert_eq!(status, StatusCode::CREATED);
    let bob_loan_id = bob_loan["id"].as_str().unwrap().to_owned();
    let fulfilled = my_reservations(&state, &bob, "?status=fulfilled").await;
    assert_eq!(fulfilled["total"], 1);
    assert_eq!(fulfilled["items"][0]["status"], "fulfilled");
    assert!(fulfilled["items"][0]["queue_position"].is_null());

    // bob 归还 → carol 顺延为 ready
    let returned = send(
        &state,
        post_empty(&format!("/api/v1/loans/{bob_loan_id}/return"), &bob),
    )
    .await;
    assert_eq!(returned.status(), StatusCode::OK);

    let carol_mine = my_reservations(&state, &carol, "?status=ready").await;
    assert_eq!(carol_mine["total"], 1);
    assert_eq!(carol_mine["items"][0]["status"], "ready");

    // carol 借书并归还
    let (status, carol_loan) = borrow(&state, &carol, &book_id).await;
    assert_eq!(status, StatusCode::CREATED);
    let carol_loan_id = carol_loan["id"].as_str().unwrap();
    let returned = send(
        &state,
        post_empty(&format!("/api/v1/loans/{carol_loan_id}/return"), &carol),
    )
    .await;
    assert_eq!(returned.status(), StatusCode::OK);

    let book = json_body(
        send(
            &state,
            get_request(&format!("/api/v1/books/{book_id}"), None),
        )
        .await,
    )
    .await;
    assert_eq!(book["available_copies"], 1);
}

#[sqlx::test]
async fn reservation_cancel_rules_and_promotion(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let alice = register_and_login(&state, "alice").await;
    let bob = register_and_login(&state, "bob").await;
    let carol = register_and_login(&state, "carol").await;
    let dave = register_and_login(&state, "dave").await;
    let eve = register_and_login(&state, "eve").await;

    // 有可借副本时无需预约
    let available_book = book_with_copies(&state, &admin, "Available Book", 1).await;
    let (status, body) = reserve(&state, &alice, &available_book).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "COPIES_AVAILABLE");

    // 图书不存在 → 404
    let (status, _) = reserve(&state, &alice, &uuid::Uuid::now_v7().to_string()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let book_id = book_with_copies(&state, &admin, "Queued Book", 1).await;

    // 未登录 → 401
    let anonymous = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/reservations",
            None,
            json!({ "book_id": book_id }),
        ),
    )
    .await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

    let (status, loan) = borrow(&state, &alice, &book_id).await;
    assert_eq!(status, StatusCode::CREATED);
    let loan_id = loan["id"].as_str().unwrap().to_owned();

    // bob、carol、dave 依次排队
    let (_, bob_res) = reserve(&state, &bob, &book_id).await;
    let (_, carol_res) = reserve(&state, &carol, &book_id).await;
    let (_, dave_res) = reserve(&state, &dave, &book_id).await;
    assert_eq!(bob_res["queue_position"], 1);
    assert_eq!(carol_res["queue_position"], 2);
    assert_eq!(dave_res["queue_position"], 3);
    let carol_res_id = carol_res["id"].as_str().unwrap().to_owned();

    // 不能取消他人的预约
    let forbidden = send(
        &state,
        post_empty(&format!("/api/v1/reservations/{carol_res_id}/cancel"), &bob),
    )
    .await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_body(forbidden).await["error"]["code"], "FORBIDDEN");

    // carol 取消自己的排队预约
    let cancelled = send(
        &state,
        post_empty(
            &format!("/api/v1/reservations/{carol_res_id}/cancel"),
            &carol,
        ),
    )
    .await;
    assert_eq!(cancelled.status(), StatusCode::OK);
    let cancelled = json_body(cancelled).await;
    assert_eq!(cancelled["status"], "cancelled");
    assert!(cancelled["queue_position"].is_null());

    // 重复取消 → 409
    let cancel_again = send(
        &state,
        post_empty(
            &format!("/api/v1/reservations/{carol_res_id}/cancel"),
            &carol,
        ),
    )
    .await;
    assert_eq!(cancel_again.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(cancel_again).await["error"]["code"],
        "INVALID_RESERVATION_STATUS"
    );

    // dave 的位置从 3 前进到 2
    let dave_mine = my_reservations(&state, &dave, "").await;
    assert_eq!(dave_mine["items"][0]["queue_position"], 2);

    // 管理员查看等待队列与非法过滤值
    let waiting = json_body(
        send(
            &state,
            get_request(
                &format!("/api/v1/reservations?book_id={book_id}&status=waiting"),
                Some(&admin),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(waiting["total"], 2);

    let bad_filter = send(
        &state,
        get_request("/api/v1/reservations?status=bogus", Some(&admin)),
    )
    .await;
    assert_eq!(bad_filter.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(bad_filter).await["error"]["code"],
        "INVALID_STATUS"
    );

    // 普通用户不能访问管理员队列
    let member_forbidden = send(&state, get_request("/api/v1/reservations", Some(&alice))).await;
    assert_eq!(member_forbidden.status(), StatusCode::FORBIDDEN);

    // alice 还书 → bob 提升为 ready，dave 仍排队
    let returned = send(
        &state,
        post_empty(&format!("/api/v1/loans/{loan_id}/return"), &alice),
    )
    .await;
    assert_eq!(returned.status(), StatusCode::OK);

    let bob_mine = my_reservations(&state, &bob, "?status=ready").await;
    assert_eq!(bob_mine["total"], 1);
    let bob_res_id = bob_mine["items"][0]["id"].as_str().unwrap().to_owned();
    let dave_mine = my_reservations(&state, &dave, "").await;
    assert_eq!(dave_mine["items"][0]["status"], "waiting");
    assert_eq!(dave_mine["items"][0]["queue_position"], 1);

    // 非持有人 dave 仍不能借
    let (status, body) = borrow(&state, &dave, &book_id).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "BOOK_RESERVED");

    // bob 取消 ready 预约 → 名额顺延给 dave
    let cancelled = send(
        &state,
        post_empty(&format!("/api/v1/reservations/{bob_res_id}/cancel"), &bob),
    )
    .await;
    assert_eq!(cancelled.status(), StatusCode::OK);
    assert_eq!(json_body(cancelled).await["status"], "cancelled");

    let dave_mine = my_reservations(&state, &dave, "?status=ready").await;
    assert_eq!(dave_mine["total"], 1);
    assert_eq!(dave_mine["items"][0]["status"], "ready");

    // dave 借书并归还，副本回到可借池
    let (status, dave_loan) = borrow(&state, &dave, &book_id).await;
    assert_eq!(status, StatusCode::CREATED);
    let dave_loan_id = dave_loan["id"].as_str().unwrap().to_owned();
    let fulfilled = my_reservations(&state, &dave, "?status=fulfilled").await;
    assert_eq!(fulfilled["total"], 1);
    let returned = send(
        &state,
        post_empty(&format!("/api/v1/loans/{dave_loan_id}/return"), &dave),
    )
    .await;
    assert_eq!(returned.status(), StatusCode::OK);

    // 管理员也可以取消他人的排队预约
    let (status, _) = borrow(&state, &alice, &book_id).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, eve_res) = reserve(&state, &eve, &book_id).await;
    assert_eq!(status, StatusCode::CREATED);
    let eve_res_id = eve_res["id"].as_str().unwrap().to_owned();
    let admin_cancel = send(
        &state,
        post_empty(&format!("/api/v1/reservations/{eve_res_id}/cancel"), &admin),
    )
    .await;
    assert_eq!(admin_cancel.status(), StatusCode::OK);
    assert_eq!(json_body(admin_cancel).await["status"], "cancelled");

    let cancelled_list = json_body(
        send(
            &state,
            get_request(
                &format!("/api/v1/reservations?book_id={book_id}&status=cancelled"),
                Some(&admin),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(cancelled_list["total"], 3);
}

#[sqlx::test]
async fn expired_ready_reservation_can_be_reclaimed(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let book_id = book_with_copies(&state, &admin, "Expiring Book", 1).await;
    let alice = register_and_login(&state, "alice").await;
    let bob = register_and_login(&state, "bob").await;
    let carol = register_and_login(&state, "carol").await;

    let (status, loan) = borrow(&state, &alice, &book_id).await;
    assert_eq!(status, StatusCode::CREATED);
    let loan_id = loan["id"].as_str().unwrap().to_owned();
    let _ = reserve(&state, &bob, &book_id).await;
    let _ = reserve(&state, &carol, &book_id).await;

    // alice 还书 → bob 的预约变为 ready
    let returned = send(
        &state,
        post_empty(&format!("/api/v1/loans/{loan_id}/return"), &alice),
    )
    .await;
    assert_eq!(returned.status(), StatusCode::OK);

    let bob_ready = my_reservations(&state, &bob, "?status=ready").await;
    assert_eq!(bob_ready["total"], 1);
    let bob_res_id = bob_ready["items"][0]["id"].as_str().unwrap().to_owned();

    // 模拟 bob 超过取书期限（第 23 章会由后台任务定期清理，这里同时验证借书时的惰性清理）
    sqlx::query("UPDATE reservations SET expires_at = now() - interval '1 hour' WHERE id = $1")
        .bind(bob_res_id.parse::<uuid::Uuid>().unwrap())
        .execute(&pool)
        .await
        .unwrap();

    // 副本无人认领：排队中的 carol 可以直接借走
    let (status, carol_loan) = borrow(&state, &carol, &book_id).await;
    assert_eq!(status, StatusCode::CREATED);
    let carol_loan_id = carol_loan["id"].as_str().unwrap().to_owned();

    // bob 的预约被惰性标记为 expired；carol 的 waiting 预约因借到书而变为 fulfilled
    let bob_mine = my_reservations(&state, &bob, "").await;
    assert_eq!(bob_mine["items"][0]["status"], "expired");
    let carol_fulfilled = my_reservations(&state, &carol, "?status=fulfilled").await;
    assert_eq!(carol_fulfilled["total"], 1);

    // 过期的 ready 预约不再有优先权；此时唯一副本已被 carol 借走
    let (status, body) = borrow(&state, &bob, &book_id).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "NO_AVAILABLE_COPY");

    // carol 归还后副本可正常借出
    let returned = send(
        &state,
        post_empty(&format!("/api/v1/loans/{carol_loan_id}/return"), &carol),
    )
    .await;
    assert_eq!(returned.status(), StatusCode::OK);
    let book = json_body(
        send(
            &state,
            get_request(&format!("/api/v1/books/{book_id}"), None),
        )
        .await,
    )
    .await;
    assert_eq!(book["available_copies"], 1);
}
