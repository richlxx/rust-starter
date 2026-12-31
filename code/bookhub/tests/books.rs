mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use bookhub::build_router;
use bookhub::state::AppState;
use common::test_state_with;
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

async fn json_body(response: Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

async fn register_and_login(state: &AppState, username: &str) -> serde_json::Value {
    let email = format!("{username}@example.com");
    let registered = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/auth/register",
            None,
            serde_json::json!({ "username": username, "email": email, "password": "password123" }),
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
            serde_json::json!({ "identifier": username, "password": "password123" }),
        ),
    )
    .await;
    assert_eq!(login.status(), StatusCode::OK);
    json_body(login).await
}

async fn admin_token(state: &AppState, pool: &PgPool) -> String {
    let tokens = register_and_login(state, "admin").await;
    sqlx::query("UPDATE users SET role = 'admin' WHERE username = 'admin'")
        .execute(pool)
        .await
        .unwrap();
    // 重新登录以签发带 admin 角色的 access token
    let login = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/auth/login",
            None,
            serde_json::json!({ "identifier": "admin", "password": "password123" }),
        ),
    )
    .await;
    let _ = tokens;
    json_body(login).await["access_token"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn create_author(state: &AppState, token: &str, name: &str) -> String {
    let response = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/authors",
            Some(token),
            serde_json::json!({ "name": name, "bio": "测试作者" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    json_body(response).await["id"].as_str().unwrap().to_owned()
}

async fn create_category(state: &AppState, token: &str, name: &str) -> String {
    let response = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/categories",
            Some(token),
            serde_json::json!({ "name": name }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    json_body(response).await["id"].as_str().unwrap().to_owned()
}

async fn create_book(
    state: &AppState,
    token: &str,
    author_id: &str,
    category_id: Option<&str>,
    title: &str,
) -> serde_json::Value {
    let response = send(
        state,
        json_request(
            Method::POST,
            "/api/v1/books",
            Some(token),
            serde_json::json!({
                "title": title,
                "author_id": author_id,
                "category_id": category_id,
                "publisher": "Test Press",
                "published_year": 2024,
                "description": "一本测试书"
            }),
        ),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::CREATED,
        "创建图书失败: {}",
        response.status()
    );
    json_body(response).await
}

#[sqlx::test]
async fn catalog_crud_search_and_permissions(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let author_id = create_author(&state, &admin, "Robert C. Martin").await;
    let category_id = create_category(&state, &admin, "软件工程").await;

    let b1 = create_book(
        &state,
        &admin,
        &author_id,
        Some(&category_id),
        "Rust in Action",
    )
    .await;
    create_book(
        &state,
        &admin,
        &author_id,
        Some(&category_id),
        "Clean Architecture",
    )
    .await;
    create_book(&state, &admin, &author_id, None, "Clean Code").await;
    assert_eq!(b1["author_name"], "Robert C. Martin");
    assert_eq!(b1["category_name"], "软件工程");
    assert_eq!(b1["available_copies"], 0);
    assert_eq!(b1["rating_avg"], 0.0);

    // 分页
    let page1 = send(
        &state,
        get_request("/api/v1/books?page=1&page_size=2", None),
    )
    .await;
    assert_eq!(page1.status(), StatusCode::OK);
    let page1 = json_body(page1).await;
    assert_eq!(page1["total"], 3);
    assert_eq!(page1["items"].as_array().unwrap().len(), 2);
    assert_eq!(page1["page"], 1);
    assert_eq!(page1["page_size"], 2);

    let page2 = json_body(
        send(
            &state,
            get_request("/api/v1/books?page=2&page_size=2", None),
        )
        .await,
    )
    .await;
    assert_eq!(page2["items"].as_array().unwrap().len(), 1);

    // 关键字搜索（标题/作者/ISBN）
    let by_keyword =
        json_body(send(&state, get_request("/api/v1/books?keyword=clean", None)).await).await;
    assert_eq!(by_keyword["total"], 2);

    // 过滤 + 排序
    let filtered = json_body(
        send(
            &state,
            get_request(
                &format!("/api/v1/books?category_id={category_id}&sort=title_asc"),
                None,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(filtered["total"], 2);
    assert_eq!(filtered["items"][0]["title"], "Clean Architecture");
    assert_eq!(filtered["items"][1]["title"], "Rust in Action");

    // 更新
    let book_id = b1["id"].as_str().unwrap();
    let updated = send(
        &state,
        json_request(
            Method::PUT,
            &format!("/api/v1/books/{book_id}"),
            Some(&admin),
            serde_json::json!({ "title": "Rust in Action, 2nd Edition" }),
        ),
    )
    .await;
    assert_eq!(updated.status(), StatusCode::OK);
    assert_eq!(
        json_body(updated).await["title"],
        "Rust in Action, 2nd Edition"
    );

    // 权限：未登录 401，普通用户 403
    let anonymous = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/books",
            None,
            serde_json::json!({ "title": "x", "author_id": author_id }),
        ),
    )
    .await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_body(anonymous).await["error"]["code"], "MISSING_TOKEN");

    let member = register_and_login(&state, "reader").await;
    let member_token = member["access_token"].as_str().unwrap();
    let forbidden = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/books",
            Some(member_token),
            serde_json::json!({ "title": "x", "author_id": author_id }),
        ),
    )
    .await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_body(forbidden).await["error"]["code"], "FORBIDDEN");
}

#[sqlx::test]
async fn book_create_validates_references_and_isbn(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;

    // 作者不存在 → 外键冲突映射为 400
    let bad_author = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/books",
            Some(&admin),
            serde_json::json!({ "title": "Orphan", "author_id": Uuid::now_v7() }),
        ),
    )
    .await;
    assert_eq!(bad_author.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(bad_author).await["error"]["code"],
        "INVALID_REFERENCE"
    );

    let author_id = create_author(&state, &admin, "Author").await;

    let invalid_year = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/books",
            Some(&admin),
            serde_json::json!({ "title": "Old", "author_id": author_id, "published_year": 99 }),
        ),
    )
    .await;
    assert_eq!(invalid_year.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(invalid_year).await["error"]["code"],
        "INVALID_YEAR"
    );

    let payload =
        serde_json::json!({ "title": "Dup", "author_id": author_id, "isbn": "978-0-00-000000-1" });
    let first = send(
        &state,
        json_request(Method::POST, "/api/v1/books", Some(&admin), payload.clone()),
    )
    .await;
    assert_eq!(first.status(), StatusCode::CREATED);
    let second = send(
        &state,
        json_request(Method::POST, "/api/v1/books", Some(&admin), payload),
    )
    .await;
    assert_eq!(second.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(second).await["error"]["code"], "ISBN_TAKEN");
}

#[sqlx::test]
async fn delete_conflicts_when_referenced(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let author_id = create_author(&state, &admin, "Author").await;
    let book = create_book(&state, &admin, &author_id, None, "Will be deleted").await;
    let book_id = book["id"].as_str().unwrap();

    // 作者仍有图书 → 409
    let author_delete = send(
        &state,
        Request::builder()
            .method(Method::DELETE)
            .uri(format!("/api/v1/authors/{author_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {admin}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(author_delete.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(author_delete).await["error"]["code"],
        "AUTHOR_IN_USE"
    );

    // 删除图书成功，再查返回 404
    let delete = send(
        &state,
        Request::builder()
            .method(Method::DELETE)
            .uri(format!("/api/v1/books/{book_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {admin}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(delete.status(), StatusCode::NO_CONTENT);

    let missing = send(
        &state,
        get_request(&format!("/api/v1/books/{book_id}"), None),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_body(missing).await["error"]["code"], "NOT_FOUND");
}

#[sqlx::test]
async fn delete_book_with_loans_conflicts(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let author_id = create_author(&state, &admin, "Loan Author").await;
    let book = create_book(&state, &admin, &author_id, None, "Borrowed Book").await;
    let book_id = book["id"].as_str().unwrap().to_owned();

    let copy = send(
        &state,
        json_request(
            Method::POST,
            &format!("/api/v1/books/{book_id}/copies"),
            Some(&admin),
            serde_json::json!({ "barcode": "BOOK-HAS-LOANS-001" }),
        ),
    )
    .await;
    assert_eq!(copy.status(), StatusCode::CREATED);

    let member = register_and_login(&state, "borrower").await;
    let member_token = member["access_token"].as_str().unwrap();
    let borrowed = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/loans",
            Some(member_token),
            serde_json::json!({ "book_id": book_id }),
        ),
    )
    .await;
    assert_eq!(borrowed.status(), StatusCode::CREATED);

    let delete = send(
        &state,
        Request::builder()
            .method(Method::DELETE)
            .uri(format!("/api/v1/books/{book_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {admin}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(delete.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(delete).await["error"]["code"], "BOOK_HAS_LOANS");
}

fn multipart_body(boundary: &str, bytes: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"cover.bin\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

#[sqlx::test]
async fn cover_upload_checks_magic_bytes_and_stores_file(pool: PgPool) {
    let state = test_state_with(pool.clone()).await;
    let admin = admin_token(&state, &pool).await;
    let author_id = create_author(&state, &admin, "Author").await;
    let book = create_book(&state, &admin, &author_id, None, "With Cover").await;
    let book_id = book["id"].as_str().unwrap().to_owned();

    let boundary = "----bookhubtestboundary";
    let png_bytes: Vec<u8> = {
        let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
        v.extend_from_slice(b"fake-png-content");
        v
    };

    // 合法 PNG 魔数
    let upload = send(
        &state,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/books/{book_id}/cover"))
            .header(header::AUTHORIZATION, format!("Bearer {admin}"))
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(multipart_body(boundary, &png_bytes)))
            .unwrap(),
    )
    .await;
    assert_eq!(upload.status(), StatusCode::OK);
    let body = json_body(upload).await;
    let cover_url = body["cover_url"].as_str().unwrap();
    assert!(cover_url.starts_with("/uploads/"));
    assert!(cover_url.ends_with(".png"));

    let file_name = cover_url.trim_start_matches("/uploads/").to_owned();
    let path = std::path::Path::new(&state.config.storage.uploads_dir).join(&file_name);
    assert!(path.exists(), "封面文件应写入磁盘: {}", path.display());
    std::fs::remove_file(&path).ok();

    // 伪装成图片的文本 → 魔数校验拒绝
    let fake_upload = send(
        &state,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/books/{book_id}/cover"))
            .header(header::AUTHORIZATION, format!("Bearer {admin}"))
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(multipart_body(
                boundary,
                b"just some text, not an image",
            )))
            .unwrap(),
    )
    .await;
    assert_eq!(fake_upload.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(fake_upload).await["error"]["code"],
        "UNSUPPORTED_IMAGE"
    );
}
