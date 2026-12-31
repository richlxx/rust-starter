mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use bookhub::build_router;
use bookhub::jobs::{overdue, reservation_sweep, stats as stats_job};
use bookhub::modules::stats::repo as stats_repo;
use bookhub::state::AppState;
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use common::test_state_with;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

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

async fn body_json(response: Response) -> serde_json::Value {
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
    body_json(login).await["access_token"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn insert_user(pool: &PgPool, username: &str, created_at: Option<DateTime<Utc>>) -> Uuid {
    let id = Uuid::now_v7();
    let email = format!("{username}@example.com");
    match created_at {
        Some(created_at) => {
            sqlx::query(
                "INSERT INTO users (id, username, email, password_hash, created_at) \
                 VALUES ($1, $2, $3, 'x', $4)",
            )
            .bind(id)
            .bind(username)
            .bind(&email)
            .bind(created_at)
            .execute(pool)
            .await
            .unwrap();
        }
        None => {
            sqlx::query(
                "INSERT INTO users (id, username, email, password_hash) VALUES ($1, $2, $3, 'x')",
            )
            .bind(id)
            .bind(username)
            .bind(&email)
            .execute(pool)
            .await
            .unwrap();
        }
    }
    id
}

async fn insert_book_and_copy(pool: &PgPool, copy_status: &str) -> (Uuid, Uuid) {
    let author_id = Uuid::now_v7();
    let book_id = Uuid::now_v7();
    let copy_id = Uuid::now_v7();
    sqlx::query("INSERT INTO authors (id, name) VALUES ($1, 'Job Author')")
        .bind(author_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO books (id, title, author_id) VALUES ($1, 'Job Book', $2)")
        .bind(book_id)
        .bind(author_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO book_copies (id, book_id, barcode, status) VALUES ($1, $2, $3, $4)")
        .bind(copy_id)
        .bind(book_id)
        .bind(format!("JOB-{}", Uuid::now_v7().simple()))
        .bind(copy_status)
        .execute(pool)
        .await
        .unwrap();
    (book_id, copy_id)
}

#[allow(clippy::too_many_arguments)]
async fn insert_loan(
    pool: &PgPool,
    user_id: Uuid,
    book_id: Uuid,
    copy_id: Uuid,
    status: &str,
    borrowed_at: DateTime<Utc>,
    due_at: DateTime<Utc>,
    returned_at: Option<DateTime<Utc>>,
) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO loans (id, user_id, book_id, copy_id, status, borrowed_at, due_at, returned_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(user_id)
    .bind(book_id)
    .bind(copy_id)
    .bind(status)
    .bind(borrowed_at)
    .bind(due_at)
    .bind(returned_at)
    .execute(pool)
    .await
    .unwrap();
    id
}

#[sqlx::test]
async fn overdue_scan_marks_overdue_and_respects_advisory_lock(pool: PgPool) {
    let user_id = insert_user(&pool, "overdue_user", None).await;
    let (book_id, copy_id) = insert_book_and_copy(&pool, "borrowed").await;
    let now = Utc::now();
    let loan_id = insert_loan(
        &pool,
        user_id,
        book_id,
        copy_id,
        "active",
        now - TimeDelta::days(31),
        now - TimeDelta::days(2) - TimeDelta::hours(5),
        None,
    )
    .await;

    // 另一条未到期借阅不应受影响
    let (book2, copy2) = insert_book_and_copy(&pool, "borrowed").await;
    let future_loan = insert_loan(
        &pool,
        user_id,
        book2,
        copy2,
        "active",
        now,
        now + TimeDelta::days(10),
        None,
    )
    .await;

    let scanned = overdue::scan_pool(&pool, 100).await.unwrap();
    assert_eq!(scanned, Some(1));

    let (status, fine): (String, i64) =
        sqlx::query_as("SELECT status, overdue_fine_cents FROM loans WHERE id = $1")
            .bind(loan_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "overdue");
    // 逾期 2 天 5 小时 → 向上取整 3 天 → 300 分
    assert_eq!(fine, 300);

    let (future_status, future_fine): (String, i64) =
        sqlx::query_as("SELECT status, overdue_fine_cents FROM loans WHERE id = $1")
            .bind(future_loan)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(future_status, "active");
    assert_eq!(future_fine, 0);

    // 幂等：再次扫描不会重复处理
    assert_eq!(overdue::scan_pool(&pool, 100).await.unwrap(), Some(0));

    // 多实例防重入：另一个事务持有同名咨询锁时，本次执行直接跳过
    let mut holder = pool.begin().await.unwrap();
    assert!(
        bookhub::jobs::try_lock(&mut holder, "overdue_scan")
            .await
            .unwrap()
    );
    let third = insert_book_and_copy(&pool, "borrowed").await;
    insert_loan(
        &pool,
        user_id,
        third.0,
        third.1,
        "active",
        now - TimeDelta::days(40),
        now - TimeDelta::days(1),
        None,
    )
    .await;
    assert_eq!(overdue::scan_pool(&pool, 100).await.unwrap(), None);
    holder.commit().await.unwrap();

    // 锁释放后恢复执行
    assert_eq!(overdue::scan_pool(&pool, 100).await.unwrap(), Some(1));
}

#[sqlx::test]
async fn reservation_sweep_expires_ready_and_promotes_waiter(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let holder = insert_user(&pool, "holder", None).await;
    let waiter = insert_user(&pool, "waiter", None).await;
    let (book_id, _copy_id) = insert_book_and_copy(&pool, "available").await;

    let expired_ready = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO reservations (id, book_id, user_id, status, created_at, ready_at, expires_at) \
         VALUES ($1, $2, $3, 'ready', now() - interval '5 days', now() - interval '4 days', now() - interval '1 hour')",
    )
    .bind(expired_ready)
    .bind(book_id)
    .bind(holder)
    .execute(&pool)
    .await
    .unwrap();

    let waiting = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO reservations (id, book_id, user_id, status, created_at) \
         VALUES ($1, $2, $3, 'waiting', now() - interval '1 day')",
    )
    .bind(waiting)
    .bind(book_id)
    .bind(waiter)
    .execute(&pool)
    .await
    .unwrap();

    // 锁被占用时跳过
    let mut holder_tx = pool.begin().await.unwrap();
    assert!(
        bookhub::jobs::try_lock(&mut holder_tx, "reservation_sweep")
            .await
            .unwrap()
    );
    assert_eq!(reservation_sweep::sweep(&state).await.unwrap(), None);
    holder_tx.commit().await.unwrap();

    let summary = reservation_sweep::sweep(&state).await.unwrap().unwrap();
    assert_eq!(summary.expired, 1);
    assert_eq!(summary.promoted, 1);

    let holder_status: String = sqlx::query_scalar("SELECT status FROM reservations WHERE id = $1")
        .bind(expired_ready)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(holder_status, "expired");

    let (waiter_status, expires_at): (String, Option<DateTime<Utc>>) =
        sqlx::query_as("SELECT status, expires_at FROM reservations WHERE id = $1")
            .bind(waiting)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(waiter_status, "ready");
    let expires_at = expires_at.expect("提升为 ready 后应设置取书期限");
    // 默认 hold_days = 3，取书期限应接近 now() + 3 天
    let days = (expires_at - Utc::now()).num_hours();
    assert!((71..=73).contains(&days), "取书期限异常: {days} 小时");

    // 再次执行无待处理项
    let again = reservation_sweep::sweep(&state).await.unwrap().unwrap();
    assert_eq!(again.expired, 0);
    assert_eq!(again.promoted, 0);
}

#[sqlx::test]
async fn stats_rollup_computes_daily_counts_idempotently_and_respects_lock(pool: PgPool) {
    let date = NaiveDate::from_ymd_opt(2026, 1, 15).unwrap();
    let at = |hour: u32| date.and_hms_opt(hour, 0, 0).unwrap().and_utc();

    let user1 = insert_user(&pool, "stats_u1", Some(at(8))).await;
    let user2 = insert_user(&pool, "stats_u2", Some(at(9))).await;
    let (book_id, copy1) = insert_book_and_copy(&pool, "available").await;
    let copy2 = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO book_copies (id, book_id, barcode, status) VALUES ($1, $2, $3, 'available')",
    )
    .bind(copy2)
    .bind(book_id)
    .bind(format!("JOB-{}", Uuid::now_v7().simple()))
    .execute(&pool)
    .await
    .unwrap();
    let copy3 = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO book_copies (id, book_id, barcode, status) VALUES ($1, $2, $3, 'borrowed')",
    )
    .bind(copy3)
    .bind(book_id)
    .bind(format!("JOB-{}", Uuid::now_v7().simple()))
    .execute(&pool)
    .await
    .unwrap();

    // 当日借出并当日归还
    insert_loan(
        &pool,
        user1,
        book_id,
        copy1,
        "returned",
        at(9),
        at(9) + TimeDelta::days(30),
        Some(at(15)),
    )
    .await;
    // 当日借出仍未归还
    insert_loan(
        &pool,
        user2,
        book_id,
        copy2,
        "active",
        at(10),
        at(10) + TimeDelta::days(30),
        None,
    )
    .await;
    // 当日到期并处于逾期状态（借出在前一天，不计入 loans_created）
    insert_loan(
        &pool,
        user1,
        book_id,
        copy3,
        "overdue",
        at(9) - TimeDelta::days(30),
        at(9),
        None,
    )
    .await;

    let reservation_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO reservations (id, book_id, user_id, status, created_at) \
         VALUES ($1, $2, $3, 'waiting', $4)",
    )
    .bind(reservation_id)
    .bind(book_id)
    .bind(user2)
    .bind(at(11))
    .execute(&pool)
    .await
    .unwrap();

    // 先持锁验证跳过
    let mut holder = pool.begin().await.unwrap();
    assert!(
        bookhub::jobs::try_lock(&mut holder, "stats_rollup")
            .await
            .unwrap()
    );
    assert!(stats_job::rollup_day(&pool, date).await.unwrap().is_none());
    holder.commit().await.unwrap();

    let stats = stats_job::rollup_day(&pool, date).await.unwrap().unwrap();
    assert_eq!(stats.stat_date, date);
    assert_eq!(stats.loans_created, 2);
    assert_eq!(stats.loans_returned, 1);
    assert_eq!(stats.loans_overdue, 1);
    assert_eq!(stats.reservations_created, 1);
    assert_eq!(stats.new_users, 2);

    // 新增一位当日注册用户后重跑：幂等 upsert 更新同一行，不产生重复
    insert_user(&pool, "stats_u3", Some(at(12))).await;
    let updated = stats_job::rollup_day(&pool, date).await.unwrap().unwrap();
    assert_eq!(updated.new_users, 3);
    let rows = stats_repo::list_recent(&pool, 10).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].new_users, 3);
}

#[sqlx::test]
async fn admin_stats_overview_requires_admin_and_returns_realtime_and_daily(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;

    let member = register_and_login(&state, "stats_member").await;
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
    assert_eq!(login.status(), StatusCode::OK);
    let admin = body_json(login).await["access_token"]
        .as_str()
        .unwrap()
        .to_owned();

    // 通过 API 准备一本有 1 个副本的书，会员借出
    let author = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/authors",
            Some(&admin),
            json!({ "name": "Stats Author" }),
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
            json!({ "title": "Stats Book", "author_id": author_id }),
        ),
    )
    .await;
    let book_id = body_json(book).await["id"].as_str().unwrap().to_owned();
    let copy = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{book_id}/copies"),
            Some(&admin),
            json!({ "barcode": format!("STATS-{}", Uuid::now_v7().simple()) }),
        ),
    )
    .await;
    assert_eq!(copy.status(), StatusCode::CREATED);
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

    // 聚合今天的统计（接口读 daily_stats）
    let today = Utc::now().date_naive();
    assert!(stats_job::rollup_day(&pool, today).await.unwrap().is_some());

    // 权限：未登录 401，普通用户 403，管理员 200
    let anonymous = send(&state, get_request("/api/v1/admin/stats/overview", None)).await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    let forbidden = send(
        &state,
        get_request("/api/v1/admin/stats/overview", Some(&member)),
    )
    .await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    let response = send(
        &state,
        get_request("/api/v1/admin/stats/overview", Some(&admin)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert!(body["generated_at"].is_string());

    let realtime = &body["realtime"];
    assert_eq!(realtime["total_users"], 2);
    assert_eq!(realtime["total_books"], 1);
    assert_eq!(realtime["total_copies"], 1);
    assert_eq!(realtime["available_copies"], 0);
    assert_eq!(realtime["open_loans"], 1);
    assert_eq!(realtime["overdue_loans"], 0);
    assert_eq!(realtime["open_reservations"], 0);
    assert_eq!(realtime["total_loans"], 1);

    let daily = body["daily"].as_array().unwrap();
    assert_eq!(daily.len(), 1);
    assert_eq!(daily[0]["stat_date"], today.to_string());
    assert_eq!(daily[0]["loans_created"], 1);
    assert_eq!(daily[0]["loans_returned"], 0);
    assert_eq!(daily[0]["new_users"], 2);
}
