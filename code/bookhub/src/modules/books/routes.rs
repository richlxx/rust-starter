use axum::Router;
use axum::routing::{get, post};

use crate::state::AppState;

use super::handler;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/books", get(handler::list).post(handler::create))
        .route(
            "/books/{id}",
            get(handler::get).put(handler::update).delete(handler::delete),
        )
        .route("/books/{id}/cover", post(handler::upload_cover))
}
