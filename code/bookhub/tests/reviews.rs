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

fn delete_request(uri: &str, token: &str) -> Request<Body> {
    Request::builder()
        .method(Method::DELETE)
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

async fn create_book(state: &AppState, admin: &str, title: &str) -> String {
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
    json_body(book).await["id"].as_str().unwrap().to_owned()
}

async fn book_rating(state: &AppState, book_id: &str) -> (f64, i64) {
    let body = json_body(
        send(
            state,
            get_request(&format!("/api/v1/books/{book_id}"), None),
        )
        .await,
    )
    .await;
    (
        body["rating_avg"].as_f64().unwrap(),
        body["rating_count"].as_i64().unwrap(),
    )
}

#[sqlx::test]
async fn review_crud_updates_book_rating(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let book_id = create_book(&state, &admin, "Review Book").await;
    let alice = register_and_login(&state, "alice").await;
    let bob = register_and_login(&state, "bob").await;

    // alice 打 5 分（内容前后空白会被裁剪）
    let created = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{book_id}/reviews"),
            Some(&alice),
            json!({ "rating": 5, "content": "  very good  " }),
        ),
    )
    .await;
    assert_eq!(created.status(), StatusCode::CREATED);
    let alice_review = json_body(created).await;
    assert_eq!(alice_review["rating"], 5);
    assert_eq!(alice_review["content"], "very good");
    assert_eq!(alice_review["username"], "alice");
    assert_eq!(alice_review["book_title"], "Review Book");
    let alice_review_id = alice_review["id"].as_str().unwrap().to_owned();
    assert_eq!(book_rating(&state, &book_id).await, (5.0, 1));

    // 同一用户重复评价 → 409
    let duplicate = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{book_id}/reviews"),
            Some(&alice),
            json!({ "rating": 4, "content": "again" }),
        ),
    )
    .await;
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(duplicate).await["error"]["code"],
        "ALREADY_REVIEWED"
    );

    // bob 打 3 分：评分均值 (5+3)/2 = 4.0
    let bob_review = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{book_id}/reviews"),
            Some(&bob),
            json!({ "rating": 3, "content": "ok" }),
        ),
    )
    .await;
    assert_eq!(bob_review.status(), StatusCode::CREATED);
    let bob_review_id = json_body(bob_review).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(book_rating(&state, &book_id).await, (4.0, 2));

    // 公开列表：最新在前
    let list = json_body(
        send(
            &state,
            get_request(&format!("/api/v1/books/{book_id}/reviews"), None),
        )
        .await,
    )
    .await;
    assert_eq!(list["total"], 2);
    assert_eq!(list["items"][0]["username"], "bob");
    assert_eq!(list["items"][1]["username"], "alice");

    // alice 把评分改成 1：均值 (1+3)/2 = 2.0，内容保持不变
    let updated = send(
        &state,
        json_request(
            Method::PUT,
            &format!("/api/v1/reviews/{alice_review_id}"),
            Some(&alice),
            json!({ "rating": 1 }),
        ),
    )
    .await;
    assert_eq!(updated.status(), StatusCode::OK);
    let updated = json_body(updated).await;
    assert_eq!(updated["rating"], 1);
    assert_eq!(updated["content"], "very good");
    assert_eq!(book_rating(&state, &book_id).await, (2.0, 2));

    // bob 不能修改 alice 的评价
    let forbidden = send(
        &state,
        json_request(
            Method::PUT,
            &format!("/api/v1/reviews/{alice_review_id}"),
            Some(&bob),
            json!({ "rating": 5 }),
        ),
    )
    .await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    // alice 删除自己的评价：只剩 bob 的 3 分
    let deleted = send(
        &state,
        delete_request(&format!("/api/v1/reviews/{alice_review_id}"), &alice),
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    assert_eq!(book_rating(&state, &book_id).await, (3.0, 1));

    let delete_again = send(
        &state,
        delete_request(&format!("/api/v1/reviews/{alice_review_id}"), &alice),
    )
    .await;
    assert_eq!(delete_again.status(), StatusCode::NOT_FOUND);

    // bob 不能删除？管理员可以删除任意评价
    let bob_forbidden = send(
        &state,
        delete_request(&format!("/api/v1/reviews/{bob_review_id}"), &alice),
    )
    .await;
    assert_eq!(bob_forbidden.status(), StatusCode::FORBIDDEN);

    let admin_delete = send(
        &state,
        delete_request(&format!("/api/v1/reviews/{bob_review_id}"), &admin),
    )
    .await;
    assert_eq!(admin_delete.status(), StatusCode::NO_CONTENT);
    assert_eq!(book_rating(&state, &book_id).await, (0.0, 0));
}

#[sqlx::test]
async fn review_validation_and_permissions(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let book_id = create_book(&state, &admin, "Validation Book").await;
    let alice = register_and_login(&state, "alice").await;

    // 未登录不能评价
    let anonymous = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{book_id}/reviews"),
            None,
            json!({ "rating": 5, "content": "hi" }),
        ),
    )
    .await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_body(anonymous).await["error"]["code"], "MISSING_TOKEN");

    // 评分越界 → 400 VALIDATION_ERROR
    for rating in [0, 6] {
        let invalid = send(
            &state,
            json_request(
                Method::POST,
                &format!("/api/v1/books/{book_id}/reviews"),
                Some(&alice),
                json!({ "rating": rating, "content": "x" }),
            ),
        )
        .await;
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            json_body(invalid).await["error"]["code"],
            "VALIDATION_ERROR"
        );
    }

    // 内容超长 → 400
    let too_long = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{book_id}/reviews"),
            Some(&alice),
            json!({ "rating": 5, "content": "字".repeat(2001) }),
        ),
    )
    .await;
    assert_eq!(too_long.status(), StatusCode::BAD_REQUEST);

    // 图书不存在 → 404
    let missing_book = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{}/reviews", uuid::Uuid::now_v7()),
            Some(&alice),
            json!({ "rating": 5, "content": "x" }),
        ),
    )
    .await;
    assert_eq!(missing_book.status(), StatusCode::NOT_FOUND);

    // 列表：图书不存在 → 404
    let missing_list = send(
        &state,
        get_request(
            &format!("/api/v1/books/{}/reviews", uuid::Uuid::now_v7()),
            None,
        ),
    )
    .await;
    assert_eq!(missing_list.status(), StatusCode::NOT_FOUND);

    // 不存在的评价 → 404
    let missing_review = send(
        &state,
        json_request(
            Method::PUT,
            &format!("/api/v1/reviews/{}", uuid::Uuid::now_v7()),
            Some(&alice),
            json!({ "rating": 3 }),
        ),
    )
    .await;
    assert_eq!(missing_review.status(), StatusCode::NOT_FOUND);
}
