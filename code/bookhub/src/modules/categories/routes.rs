use axum::Router;
use axum::routing::get;

use crate::state::AppState;

use super::handler;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/categories", get(handler::list).post(handler::create))
        .route(
            "/categories/{id}",
            get(handler::get)
                .put(handler::update)
                .delete(handler::delete),
        )
}
