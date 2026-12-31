mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use bookhub::build_router;
use bookhub::cache;
use bookhub::config::AppConfig;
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

async fn redis_ttl(state: &AppState, key: &str) -> i64 {
    let mut conn = state.redis.clone();
    redis::cmd("TTL")
        .arg(key)
        .query_async::<i64>(&mut conn)
        .await
        .unwrap()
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

async fn add_copy(state: &AppState, admin: &str, book_id: &str, barcode: &str) {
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
    assert_eq!(response.status(), StatusCode::CREATED);
}

#[sqlx::test]
async fn book_detail_cache_invalidation_and_negative_cache(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let author_id = create_author(&state, &admin, "Cache Author").await;
    let book_id = create_book(&state, &admin, &author_id, "Cached Book").await;
    let detail_key = cache::book_detail_key(book_id.parse().unwrap());

    // 创建后详情已被 get() 回填到缓存
    let raw = cache::get(&state.redis, &detail_key)
        .await
        .unwrap()
        .expect("创建后应写入缓存");
    assert!(raw.contains("Cached Book"));
    let ttl = redis_ttl(&state, &detail_key).await;
    assert!(
        (1..=360).contains(&ttl),
        "详情 TTL 应在 300+抖动范围内，实际 {ttl}"
    );

    // 直接改数据库不改缓存：读接口仍返回缓存值，证明命中缓存
    sqlx::query("UPDATE books SET title = 'DB Only Title' WHERE id = $1")
        .bind(book_id.parse::<uuid::Uuid>().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let cached = json_body(
        send(
            &state,
            get_request(&format!("/api/v1/books/{book_id}"), None),
        )
        .await,
    )
    .await;
    assert_eq!(cached["title"], "Cached Book");

    // 通过 API 更新：失效旧缓存并回填新值
    let updated = send(
        &state,
        json_request(
            Method::PUT,
            &format!("/api/v1/books/{book_id}"),
            Some(&admin),
            json!({ "title": "Updated Title" }),
        ),
    )
    .await;
    assert_eq!(updated.status(), StatusCode::OK);
    assert_eq!(json_body(updated).await["title"], "Updated Title");
    let raw = cache::get(&state.redis, &detail_key)
        .await
        .unwrap()
        .unwrap();
    assert!(raw.contains("Updated Title"));

    // 删除后缓存被清除；再次读取得到 404，并写入负缓存 "null"（防穿透）
    let deleted = send(
        &state,
        Request::builder()
            .method(Method::DELETE)
            .uri(format!("/api/v1/books/{book_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {admin}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    assert!(
        cache::get(&state.redis, &detail_key)
            .await
            .unwrap()
            .is_none()
    );

    let missing = send(
        &state,
        get_request(&format!("/api/v1/books/{book_id}"), None),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_body(missing).await["error"]["code"], "NOT_FOUND");
    assert_eq!(
        cache::get(&state.redis, &detail_key)
            .await
            .unwrap()
            .as_deref(),
        Some("null")
    );
    let ttl = redis_ttl(&state, &detail_key).await;
    assert!(
        (1..=60).contains(&ttl),
        "负缓存 TTL 应为 60 秒以内，实际 {ttl}"
    );

    // 第二次 404 直接由负缓存返回
    let missing_again = send(
        &state,
        get_request(&format!("/api/v1/books/{book_id}"), None),
    )
    .await;
    assert_eq!(missing_again.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn hot_books_orders_by_recent_loans_and_is_cached(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let author_id = create_author(&state, &admin, "Hot Author").await;
    let cold_id = create_book(&state, &admin, &author_id, "Cold Book").await;
    let hot_id = create_book(&state, &admin, &author_id, "Hot Book").await;
    add_copy(&state, &admin, &cold_id, "HOT-COPIES-1").await;
    add_copy(&state, &admin, &hot_id, "HOT-COPIES-2").await;
    let member = register_and_login(&state, "reader").await;

    // 同一 Redis 跨测试共享，先清掉可能残留的榜单缓存
    let key7 = cache::hot_books_key(7);
    cache::del(&state.redis, &key7).await.unwrap();

    // 借走 Hot Book，使其近 30 天借阅次数为 1
    let borrowed = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/loans",
            Some(&member),
            json!({ "book_id": hot_id }),
        ),
    )
    .await;
    assert_eq!(borrowed.status(), StatusCode::CREATED);

    let page = json_body(send(&state, get_request("/api/v1/books/hot?limit=7", None)).await).await;
    let titles: Vec<&str> = page
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, vec!["Hot Book", "Cold Book"]);
    let raw = cache::get(&state.redis, &key7)
        .await
        .unwrap()
        .expect("热门榜应写入缓存");
    assert!(raw.contains("Hot Book"));
    let ttl = redis_ttl(&state, &key7).await;
    assert!(
        (1..=360).contains(&ttl),
        "热门榜 TTL 应在 300+抖动范围内，实际 {ttl}"
    );

    // 再借走 Cold Book：两者借阅次数打平，按 id 升序 Cold Book 应排第一
    let borrowed = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/loans",
            Some(&member),
            json!({ "book_id": cold_id }),
        ),
    )
    .await;
    assert_eq!(borrowed.status(), StatusCode::CREATED);

    // 缓存未过期：仍然返回旧榜单（允许适度滞后）
    let cached =
        json_body(send(&state, get_request("/api/v1/books/hot?limit=7", None)).await).await;
    assert_eq!(cached[0]["title"], "Hot Book");

    // 删除缓存后重新计算，排序反映最新借阅情况
    cache::del(&state.redis, &key7).await.unwrap();
    let fresh = json_body(send(&state, get_request("/api/v1/books/hot?limit=7", None)).await).await;
    assert_eq!(fresh[0]["title"], "Cold Book");

    // limit 被限制在 1..=50：999 归一化为 50
    let key50 = cache::hot_books_key(50);
    cache::del(&state.redis, &key50).await.unwrap();
    let clamped = send(&state, get_request("/api/v1/books/hot?limit=999", None)).await;
    assert_eq!(clamped.status(), StatusCode::OK);
    assert_eq!(json_body(clamped).await.as_array().unwrap().len(), 2);
    assert!(cache::get(&state.redis, &key50).await.unwrap().is_some());
}

#[sqlx::test]
async fn concurrent_detail_reads_succeed_and_share_cache(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let author_id = create_author(&state, &admin, "Concurrent Author").await;
    let book_id = create_book(&state, &admin, &author_id, "Concurrent Cached").await;
    let detail_key = cache::book_detail_key(book_id.parse().unwrap());
    cache::del(&state.redis, &detail_key).await.unwrap();

    // 缓存冷启动时并发读取：一个请求抢到重建锁回源，其余等待或降级，全部应成功
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let state = state.clone();
        let book_id = book_id.clone();
        set.spawn(async move {
            let response = send(
                &state,
                get_request(&format!("/api/v1/books/{book_id}"), None),
            )
            .await;
            let status = response.status();
            let body = json_body(response).await;
            (status, body)
        });
    }
    let mut successes = 0;
    while let Some(result) = set.join_next().await {
        let (status, body) = result.unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["title"], "Concurrent Cached");
        successes += 1;
    }
    assert_eq!(successes, 8);
    assert!(
        cache::get(&state.redis, &detail_key)
            .await
            .unwrap()
            .is_some()
    );

    // 也验证一下配置读取（避免测试仅依赖 env! 路径的隐式假设）
    let _config: AppConfig = common::load_test_config();
}
