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

async fn create_author(state: &AppState, admin: &str, name: &str) -> String {
    let response = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/authors",
            Some(admin),
            json!({ "name": name }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    json_body(response).await["id"].as_str().unwrap().to_owned()
}

async fn create_book(state: &AppState, admin: &str, author_id: &str, title: &str) -> String {
    let response = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/books",
            Some(admin),
            json!({ "title": title, "author_id": author_id }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    json_body(response).await["id"].as_str().unwrap().to_owned()
}

async fn add_copy(state: &AppState, admin: &str, book_id: &str, barcode: &str) -> String {
    let response = send(
        state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{book_id}/copies"),
            Some(admin),
            json!({ "barcode": barcode }),
        ),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::CREATED,
        "入库失败: {}",
        response.status()
    );
    json_body(response).await["id"].as_str().unwrap().to_owned()
}

/// 创建一本带 `copy_count` 个副本的图书，返回 (book_id, copy_ids)。
async fn book_with_copies(
    state: &AppState,
    admin: &str,
    title: &str,
    copy_count: usize,
) -> (String, Vec<String>) {
    let author_id = create_author(state, admin, &format!("{title} 作者")).await;
    let book_id = create_book(state, admin, &author_id, title).await;
    let mut copy_ids = Vec::new();
    for i in 0..copy_count {
        let barcode = format!("BC-{}-{i}", uuid::Uuid::now_v7().simple());
        copy_ids.push(add_copy(state, admin, &book_id, &barcode).await);
    }
    (book_id, copy_ids)
}

async fn borrow(state: &AppState, token: &str, book_id: &str) -> Response {
    send(
        state,
        json_request(
            Method::POST,
            "/api/v1/loans",
            Some(token),
            json!({ "book_id": book_id }),
        ),
    )
    .await
}

fn parse_ts(value: &serde_json::Value) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value.as_str().unwrap())
        .unwrap()
        .with_timezone(&Utc)
}

#[sqlx::test]
async fn borrow_and_return_lifecycle(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let (book_id, _copies) = book_with_copies(&state, &admin, "Programming Rust", 1).await;
    let member = register_and_login(&state, "alice").await;
    let other = register_and_login(&state, "bob").await;

    let borrowed = borrow(&state, &member, &book_id).await;
    assert_eq!(borrowed.status(), StatusCode::CREATED);
    let loan = json_body(borrowed).await;
    assert_eq!(loan["status"], "active");
    assert_eq!(loan["username"], "alice");
    assert_eq!(loan["book_title"], "Programming Rust");
    assert_eq!(loan["renew_count"], 0);
    assert!(loan["returned_at"].is_null());
    assert_eq!(loan["is_overdue"], false);
    assert_eq!(loan["current_fine_cents"], 0);
    assert_eq!(
        parse_ts(&loan["due_at"]) - parse_ts(&loan["borrowed_at"]),
        TimeDelta::days(30)
    );
    let loan_id = loan["id"].as_str().unwrap().to_owned();

    // 借出后书的可借副本数变为 0
    let book = json_body(
        send(
            &state,
            get_request(&format!("/api/v1/books/{book_id}"), None),
        )
        .await,
    )
    .await;
    assert_eq!(book["available_copies"], 0);

    // 我的借阅
    let mine =
        json_body(send(&state, get_request("/api/v1/users/me/loans", Some(&member))).await).await;
    assert_eq!(mine["total"], 1);
    assert_eq!(mine["items"][0]["id"], loan_id);

    // 管理员列表可按状态过滤
    let admin_list = json_body(
        send(
            &state,
            get_request("/api/v1/loans?status=active", Some(&admin)),
        )
        .await,
    )
    .await;
    assert_eq!(admin_list["total"], 1);

    // 普通用户不能调用管理员列表
    let forbidden = send(&state, get_request("/api/v1/loans", Some(&member))).await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    // 其他用户不能归还别人的借阅
    let other_return = send(
        &state,
        post_empty(&format!("/api/v1/loans/{loan_id}/return"), &other),
    )
    .await;
    assert_eq!(other_return.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_body(other_return).await["error"]["code"], "FORBIDDEN");

    // 本人归还
    let returned = send(
        &state,
        post_empty(&format!("/api/v1/loans/{loan_id}/return"), &member),
    )
    .await;
    assert_eq!(returned.status(), StatusCode::OK);
    let returned = json_body(returned).await;
    assert_eq!(returned["status"], "returned");
    assert!(!returned["returned_at"].is_null());
    assert_eq!(returned["overdue_fine_cents"], 0);
    assert_eq!(returned["current_fine_cents"], 0);
    assert_eq!(returned["is_overdue"], false);

    // 重复归还 → 409
    let again = send(
        &state,
        post_empty(&format!("/api/v1/loans/{loan_id}/return"), &member),
    )
    .await;
    assert_eq!(again.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(again).await["error"]["code"],
        "LOAN_ALREADY_RETURNED"
    );

    // 副本回到可借池
    let book = json_body(
        send(
            &state,
            get_request(&format!("/api/v1/books/{book_id}"), None),
        )
        .await,
    )
    .await;
    assert_eq!(book["available_copies"], 1);

    // 管理员也可以代为归还
    let second = json_body(borrow(&state, &other, &book_id).await).await;
    let second_id = second["id"].as_str().unwrap();
    let admin_return = send(
        &state,
        post_empty(&format!("/api/v1/loans/{second_id}/return"), &admin),
    )
    .await;
    assert_eq!(admin_return.status(), StatusCode::OK);
}

#[sqlx::test]
async fn concurrent_borrows_never_exceed_copies(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let (book_id, _copies) = book_with_copies(&state, &admin, "Hot Book", 3).await;

    let mut tokens = Vec::new();
    for i in 0..10 {
        tokens.push(register_and_login(&state, &format!("reader{i}")).await);
    }

    // 10 个并发借阅请求竞争 3 个副本
    let mut set = tokio::task::JoinSet::new();
    for token in tokens {
        let state = state.clone();
        let book_id = book_id.clone();
        set.spawn(async move {
            let response = borrow(&state, &token, &book_id).await;
            let status = response.status();
            let body = json_body(response).await;
            (status, body)
        });
    }

    let mut succeeded_copies = Vec::new();
    let mut conflict_codes = Vec::new();
    while let Some(result) = set.join_next().await {
        let (status, body) = result.unwrap();
        if status == StatusCode::CREATED {
            succeeded_copies.push(body["copy_id"].as_str().unwrap().to_owned());
        } else {
            assert_eq!(status, StatusCode::CONFLICT, "非预期响应: {body}");
            conflict_codes.push(body["error"]["code"].as_str().unwrap().to_owned());
        }
    }

    assert_eq!(succeeded_copies.len(), 3, "3 个副本应恰好借出 3 次");
    assert_eq!(conflict_codes.len(), 7);
    assert!(
        conflict_codes
            .iter()
            .all(|code| code == "NO_AVAILABLE_COPY")
    );

    // 三个成功请求拿到的是三个不同的副本
    succeeded_copies.sort();
    succeeded_copies.dedup();
    assert_eq!(succeeded_copies.len(), 3);

    // 数据库层面同样只有 3 条未归还借阅
    let open_loans: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM loans WHERE book_id = $1 AND status IN ('active', 'overdue')",
    )
    .bind(book_id.parse::<uuid::Uuid>().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(open_loans, 3);

    let book = json_body(
        send(
            &state,
            get_request(&format!("/api/v1/books/{book_id}"), None),
        )
        .await,
    )
    .await;
    assert_eq!(book["available_copies"], 0);
}

#[sqlx::test]
async fn borrow_rules_limit_duplicate_and_overdue(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let member = register_and_login(&state, "carol").await;

    let mut books = Vec::new();
    for i in 1..=6 {
        let (book_id, _) = book_with_copies(&state, &admin, &format!("Book {i}"), 1).await;
        books.push(book_id);
    }

    // 借第 1 本，再次借同一本 → ALREADY_BORROWED
    let first = borrow(&state, &member, &books[0]).await;
    assert_eq!(first.status(), StatusCode::CREATED);
    let first_loan = json_body(first).await;
    let first_loan_id = first_loan["id"].as_str().unwrap().to_owned();

    let duplicate = borrow(&state, &member, &books[0]).await;
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(duplicate).await["error"]["code"],
        "ALREADY_BORROWED"
    );

    // 借满 5 本（配置 max_active_loans = 5）
    let mut second_loan_id = String::new();
    for book_id in &books[1..5] {
        let response = borrow(&state, &member, book_id).await;
        assert_eq!(response.status(), StatusCode::CREATED);
        if second_loan_id.is_empty() {
            second_loan_id = json_body(response).await["id"].as_str().unwrap().to_owned();
        }
    }

    // 第 6 本 → 超出上限
    let limit = borrow(&state, &member, &books[5]).await;
    assert_eq!(limit.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(limit).await["error"]["code"],
        "LOAN_LIMIT_EXCEEDED"
    );

    // 把第 1 笔借阅改为逾期两天半（留出时钟偏差余量，向上取整稳定为 3 天）
    sqlx::query(
        "UPDATE loans SET status = 'overdue', due_at = now() - interval '2 days 12 hours' WHERE id = $1",
    )
    .bind(first_loan_id.parse::<uuid::Uuid>().unwrap())
    .execute(&pool)
    .await
    .unwrap();

    // 归还一本正常的（释放额度），再借第 6 本 → 因存在逾期被拒绝
    let returned = send(
        &state,
        post_empty(&format!("/api/v1/loans/{second_loan_id}/return"), &member),
    )
    .await;
    assert_eq!(returned.status(), StatusCode::OK);

    let blocked = borrow(&state, &member, &books[5]).await;
    assert_eq!(blocked.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(blocked).await["error"]["code"],
        "OVERDUE_LOANS_EXIST"
    );

    // 逾期列表实时显示逾期状态与罚金（逾期 2.5 天 → 向上取整 3 天 → 300 分）
    let overdue = json_body(
        send(
            &state,
            get_request("/api/v1/users/me/loans?status=overdue", Some(&member)),
        )
        .await,
    )
    .await;
    assert_eq!(overdue["total"], 1);
    assert_eq!(overdue["items"][0]["is_overdue"], true);
    assert_eq!(overdue["items"][0]["current_fine_cents"], 300);

    // 归还逾期借阅：结算罚金 300 分
    let returned = send(
        &state,
        post_empty(&format!("/api/v1/loans/{first_loan_id}/return"), &member),
    )
    .await;
    assert_eq!(returned.status(), StatusCode::OK);
    let returned = json_body(returned).await;
    assert_eq!(returned["status"], "returned");
    assert_eq!(returned["overdue_fine_cents"], 300);
    assert_eq!(returned["current_fine_cents"], 300);
    assert_eq!(returned["is_overdue"], false);

    // 逾期清除后可以继续借第 6 本
    let last = borrow(&state, &member, &books[5]).await;
    assert_eq!(last.status(), StatusCode::CREATED);
}

#[sqlx::test]
async fn renew_rules_and_limit(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let member = register_and_login(&state, "dave").await;
    let other = register_and_login(&state, "eve").await;

    let (book_id, _) = book_with_copies(&state, &admin, "Renewable", 2).await;
    let loan = json_body(borrow(&state, &member, &book_id).await).await;
    let loan_id = loan["id"].as_str().unwrap().to_owned();
    let original_due = parse_ts(&loan["due_at"]);

    // 别人不能续借
    let forbidden = send(
        &state,
        post_empty(&format!("/api/v1/loans/{loan_id}/renew"), &other),
    )
    .await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    // 第一次续借成功：到期时间 +30 天
    let renewed = send(
        &state,
        post_empty(&format!("/api/v1/loans/{loan_id}/renew"), &member),
    )
    .await;
    assert_eq!(renewed.status(), StatusCode::OK);
    let renewed = json_body(renewed).await;
    assert_eq!(renewed["renew_count"], 1);
    assert_eq!(
        parse_ts(&renewed["due_at"]) - original_due,
        TimeDelta::days(30)
    );

    // 第二次续借超过 max_renews = 1
    let again = send(
        &state,
        post_empty(&format!("/api/v1/loans/{loan_id}/renew"), &member),
    )
    .await;
    assert_eq!(again.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(again).await["error"]["code"],
        "RENEW_LIMIT_REACHED"
    );

    // 已归还的借阅不能续借
    let _ = send(
        &state,
        post_empty(&format!("/api/v1/loans/{loan_id}/return"), &member),
    )
    .await;
    let returned_renew = send(
        &state,
        post_empty(&format!("/api/v1/loans/{loan_id}/renew"), &member),
    )
    .await;
    assert_eq!(returned_renew.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(returned_renew).await["error"]["code"],
        "LOAN_ALREADY_RETURNED"
    );

    // 已逾期（仍在借期内记录）不能续借
    let second = json_body(borrow(&state, &member, &book_id).await).await;
    let second_id = second["id"].as_str().unwrap().to_owned();
    sqlx::query("UPDATE loans SET due_at = now() - interval '1 hour' WHERE id = $1")
        .bind(second_id.parse::<uuid::Uuid>().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let overdue_renew = send(
        &state,
        post_empty(&format!("/api/v1/loans/{second_id}/renew"), &member),
    )
    .await;
    assert_eq!(overdue_renew.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(overdue_renew).await["error"]["code"],
        "LOAN_OVERDUE"
    );
}

#[sqlx::test]
async fn copy_management_and_status_rules(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let member = register_and_login(&state, "frank").await;

    let author_id = create_author(&state, &admin, "Author").await;
    let book_id = create_book(&state, &admin, &author_id, "Copies Book").await;

    // 普通用户不能入库
    let forbidden = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{book_id}/copies"),
            Some(&member),
            json!({ "barcode": "X-1" }),
        ),
    )
    .await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    // 校验条码长度
    let invalid = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{book_id}/copies"),
            Some(&admin),
            json!({ "barcode": "ab" }),
        ),
    )
    .await;
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(invalid).await["error"]["code"],
        "VALIDATION_ERROR"
    );

    let copy = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{book_id}/copies"),
            Some(&admin),
            json!({ "barcode": "BC-1001" }),
        ),
    )
    .await;
    assert_eq!(copy.status(), StatusCode::CREATED);
    let copy = json_body(copy).await;
    assert_eq!(copy["status"], "available");
    let copy_id = copy["id"].as_str().unwrap().to_owned();

    // 重复条码 → 409
    let duplicate = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{book_id}/copies"),
            Some(&admin),
            json!({ "barcode": "BC-1001" }),
        ),
    )
    .await;
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(duplicate).await["error"]["code"], "BARCODE_TAKEN");

    // 不存在的图书 → 404
    let missing_book = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{}/copies", uuid::Uuid::now_v7()),
            Some(&admin),
            json!({ "barcode": "BC-XXXX" }),
        ),
    )
    .await;
    assert_eq!(missing_book.status(), StatusCode::NOT_FOUND);

    // 管理员查看副本列表
    let list = json_body(
        send(
            &state,
            get_request(&format!("/api/v1/books/{book_id}/copies"), Some(&admin)),
        )
        .await,
    )
    .await;
    assert_eq!(list.as_array().unwrap().len(), 1);

    // 非法状态值
    let patch = |status: &str| {
        let state = state.clone();
        let admin = admin.clone();
        let copy_id = copy_id.clone();
        let status = status.to_owned();
        async move {
            let response = send(
                &state,
                Request::builder()
                    .method(Method::PATCH)
                    .uri(format!("/api/v1/copies/{copy_id}/status"))
                    .header(header::AUTHORIZATION, format!("Bearer {admin}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({ "status": status }).to_string()))
                    .unwrap(),
            )
            .await;
            (response.status(), json_body(response).await)
        }
    };

    let (status, body) = patch("borrowed").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "INVALID_STATUS");

    // 借出中的副本不能手工改状态
    let borrowed = json_body(borrow(&state, &member, &book_id).await).await;
    let loan_id = borrowed["id"].as_str().unwrap().to_owned();
    let (status, body) = patch("repair").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "COPY_HAS_OPEN_LOAN");

    // 归还后可以标记为维修，再恢复可借
    let _ = send(
        &state,
        post_empty(&format!("/api/v1/loans/{loan_id}/return"), &member),
    )
    .await;
    let (status, body) = patch("repair").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "repair");
    let (status, body) = patch("available").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "available");

    // 不存在的副本 → 404
    let missing = send(
        &state,
        Request::builder()
            .method(Method::PATCH)
            .uri(format!("/api/v1/copies/{}/status", uuid::Uuid::now_v7()))
            .header(header::AUTHORIZATION, format!("Bearer {admin}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "status": "lost" }).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn borrow_permissions_and_validation(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let (book_id, _) = book_with_copies(&state, &admin, "Auth Book", 1).await;
    let member = register_and_login(&state, "grace").await;

    // 未登录 → 401
    let anonymous = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/loans",
            None,
            json!({ "book_id": book_id }),
        ),
    )
    .await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_body(anonymous).await["error"]["code"], "MISSING_TOKEN");

    // 图书不存在 → 404
    let missing = borrow(&state, &member, &uuid::Uuid::now_v7().to_string()).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    // 合法的状态过滤值之外 → 400
    let bad_filter = send(
        &state,
        get_request("/api/v1/users/me/loans?status=unknown", Some(&member)),
    )
    .await;
    assert_eq!(bad_filter.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(bad_filter).await["error"]["code"],
        "INVALID_STATUS"
    );

    // 令牌签发后账号被禁用 → 403 USER_DISABLED
    sqlx::query("UPDATE users SET status = 'disabled' WHERE username = 'grace'")
        .execute(&pool)
        .await
        .unwrap();
    let disabled = borrow(&state, &member, &book_id).await;
    assert_eq!(disabled.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_body(disabled).await["error"]["code"], "USER_DISABLED");
}
