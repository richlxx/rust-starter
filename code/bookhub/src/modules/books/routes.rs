use axum::Router;
use axum::routing::{get, post};

use crate::state::AppState;

use super::handler;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/books", get(handler::list).post(handler::create))
        // 静态路径 /books/hot 优先于参数路径 /books/{id} 匹配（matchit 的静态优先规则）
        .route("/books/hot", get(handler::hot))
        .route(
            "/books/{id}",
            get(handler::get)
                .put(handler::update)
                .delete(handler::delete),
        )
        .route("/books/{id}/cover", post(handler::upload_cover))
}
