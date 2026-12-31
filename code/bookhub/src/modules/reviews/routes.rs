use axum::Router;
use axum::routing::{get, put};

use crate::state::AppState;

use super::handler;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/books/{book_id}/reviews",
            get(handler::list_by_book).post(handler::create),
        )
        .route(
            "/reviews/{id}",
            put(handler::update).delete(handler::delete),
        )
}
