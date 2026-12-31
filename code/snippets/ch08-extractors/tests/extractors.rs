use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use ch08_extractors::{AppState, app};
use tower::ServiceExt;

async fn send(state: &AppState, request: Request<Body>) -> Response {
    app(state.clone()).oneshot(request).await.unwrap()
}

fn json_request(method: Method, uri: &str, body: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn json_body(response: Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn create_then_list_and_get_book() {
    let state = AppState::new();
    let created = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/books",
            serde_json::json!({ "title": "Rust in Action", "author": "Tim McNamara" }),
        ),
    )
    .await;
    assert_eq!(created.status(), StatusCode::CREATED);
    assert_eq!(created.headers()["x-handled-for"], "anonymous");
    let book = json_body(created).await;
    assert_eq!(book["id"], 1);
    assert_eq!(book["title"], "Rust in Action");

    let list = send(
        &state,
        Request::get("/api/v1/books").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(list.status(), StatusCode::OK);
    let books = json_body(list).await;
    assert_eq!(books.as_array().unwrap().len(), 1);

    let detail = send(
        &state,
        Request::get("/api/v1/books/1").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(detail.status(), StatusCode::OK);
    assert_eq!(json_body(detail).await["author"], "Tim McNamara");
}

#[tokio::test]
async fn query_filters_by_keyword() {
    let state = AppState::new();
    state.insert("The Rust Programming Language", "Steve Klabnik");
    state.insert("Programming Rust", "Jim Blandy");
    state.insert("Designing Data-Intensive Applications", "Martin Kleppmann");

    let response = send(
        &state,
        Request::get("/api/v1/books?keyword=rust")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let books = json_body(response).await;
    assert_eq!(books.as_array().unwrap().len(), 2);

    let response = send(
        &state,
        Request::get("/api/v1/books?keyword=kleppmann")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let books = json_body(response).await;
    assert_eq!(books.as_array().unwrap().len(), 1);
    assert_eq!(books[0]["title"], "Designing Data-Intensive Applications");
}

#[tokio::test]
async fn custom_extractor_reads_header() {
    let state = AppState::new();
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/books")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-client-name", "book-cli")
        .body(Body::from(r#"{"title":"Rust","author":"Someone"}"#))
        .unwrap();
    let response = send(&state, request).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()["x-handled-for"], "book-cli");
}

#[tokio::test]
async fn validation_error_returns_400_envelope() {
    let state = AppState::new();
    let response = send(
        &state,
        json_request(
            Method::POST,
            "/api/v1/books",
            serde_json::json!({ "title": "   ", "author": "X" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = json_body(response).await;
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
    assert!(state.is_empty());
}

#[tokio::test]
async fn missing_book_and_unknown_route_return_json_404() {
    let state = AppState::new();
    let missing = send(
        &state,
        Request::get("/api/v1/books/99")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_body(missing).await["error"]["code"], "BOOK_NOT_FOUND");

    let unknown = send(&state, Request::get("/nope").body(Body::empty()).unwrap()).await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_body(unknown).await["error"]["code"], "ROUTE_NOT_FOUND");
}
