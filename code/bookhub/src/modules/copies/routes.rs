use axum::Router;
use axum::routing::{get, patch};

use crate::state::AppState;

use super::handler;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/books/{book_id}/copies",
            get(handler::list).post(handler::create),
        )
        .route("/copies/{id}/status", patch(handler::update_status))
}
