//! 第 8 章：路由、提取器与响应。
//!
//! 演示 `State`、`Path`、`Query`、`Json` 提取器，自定义 `FromRequestParts` 提取器，
//! 嵌套路由、fallback，以及通过 `IntoResponse` 组合状态码与 JSON 响应。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

/// 应用共享状态：用 `Arc<Mutex<...>>` 模拟一个内存“数据库”。
#[derive(Clone, Default)]
pub struct AppState {
    books: Arc<Mutex<HashMap<u32, Book>>>,
}

impl AppState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 插入一本图书并返回创建结果（id 自增）。
    pub fn insert(&self, title: &str, author: &str) -> Book {
        let mut books = self.books.lock().expect("books mutex poisoned");
        let id = books.keys().max().copied().unwrap_or(0) + 1;
        let book = Book {
            id,
            title: title.to_owned(),
            author: author.to_owned(),
        };
        books.insert(id, book.clone());
        book
    }

    pub fn len(&self) -> usize {
        self.books.lock().expect("books mutex poisoned").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Book {
    pub id: u32,
    pub title: String,
    pub author: String,
}

/// 查询参数：所有字段都可选，缺失时使用默认值。
#[derive(Debug, Deserialize)]
pub struct ListQuery {
    pub keyword: Option<String>,
    #[serde(default = "default_page")]
    pub page: u32,
}

fn default_page() -> u32 {
    1
}

/// 创建图书的请求体。
#[derive(Debug, Deserialize)]
pub struct CreateBook {
    pub title: String,
    pub author: String,
}

/// 自定义提取器：读取 `x-client-name` 请求头，缺省为 `anonymous`。
/// 任何实现了 `FromRequestParts` 的类型都可以作为 handler 的参数。
pub struct ClientName(pub String);

impl<S> FromRequestParts<S> for ClientName
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let name = parts
            .headers
            .get("x-client-name")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("anonymous");
        Ok(ClientName(name.to_owned()))
    }
}

const PAGE_SIZE: usize = 10;

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok" }))
}

/// `State` + `Query` 提取器：按关键字过滤并分页。
async fn list_books(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> Json<Vec<Book>> {
    let books = state.books.lock().expect("books mutex poisoned");
    let keyword = query.keyword.as_deref().map(str::to_lowercase);
    let mut result: Vec<Book> = books
        .values()
        .filter(|book| match &keyword {
            Some(kw) => {
                book.title.to_lowercase().contains(kw) || book.author.to_lowercase().contains(kw)
            }
            None => true,
        })
        .cloned()
        .collect();
    result.sort_by_key(|book| book.id);
    let page = query.page.max(1) as usize;
    Json(
        result
            .into_iter()
            .skip((page - 1) * PAGE_SIZE)
            .take(PAGE_SIZE)
            .collect(),
    )
}

/// `State` + `Path` 提取器；找不到时手工构造错误响应。
async fn get_book(State(state): State<AppState>, Path(id): Path<u32>) -> Response {
    let books = state.books.lock().expect("books mutex poisoned");
    match books.get(&id) {
        Some(book) => Json(book.clone()).into_response(),
        None => error_response(
            StatusCode::NOT_FOUND,
            "BOOK_NOT_FOUND",
            format!("图书 {id} 不存在"),
        ),
    }
}

/// `Json` 是消耗请求体的提取器，必须放在参数列表最后。
/// `ClientName` 是自定义提取器，这里用它回显调用方名称。
async fn create_book(
    State(state): State<AppState>,
    ClientName(client): ClientName,
    Json(payload): Json<CreateBook>,
) -> Response {
    if payload.title.trim().is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
            "title 不能为空".to_owned(),
        );
    }
    let book = state.insert(payload.title.trim(), payload.author.trim());
    let mut response = (StatusCode::CREATED, Json(book)).into_response();
    let handled_for = if client == "anonymous" {
        "anonymous"
    } else {
        client.as_str()
    };
    if let Ok(value) = HeaderValue::from_str(handled_for) {
        response.headers_mut().insert("x-handled-for", value);
    }
    response
}

async fn hello(Path(name): Path<String>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "message": format!("你好，{name}！") }))
}

/// 未匹配到任何路由时统一返回 JSON 错误信封。
async fn fallback() -> Response {
    error_response(
        StatusCode::NOT_FOUND,
        "ROUTE_NOT_FOUND",
        "接口不存在".to_owned(),
    )
}

fn error_response(status: StatusCode, code: &str, message: String) -> Response {
    (
        status,
        Json(serde_json::json!({
            "error": { "code": code, "message": message }
        })),
    )
        .into_response()
}

/// 装配路由：`/api/v1` 下的子路由用 `nest` 挂载，`/health` 直接挂在根上。
pub fn app(state: AppState) -> Router {
    let api_v1 = Router::new()
        .route("/books", get(list_books).post(create_book))
        .route("/books/{id}", get(get_book))
        .route("/hello/{name}", get(hello))
        .with_state(state);

    Router::new()
        .route("/health", get(health))
        .nest("/api/v1", api_v1)
        .fallback(fallback)
}
