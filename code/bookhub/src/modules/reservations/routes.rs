use axum::Router;
use axum::routing::{get, post};

use crate::state::AppState;

use super::handler;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/reservations",
            get(handler::admin_list).post(handler::create),
        )
        .route("/reservations/{id}/cancel", post(handler::cancel))
        .route("/users/me/reservations", get(handler::list_mine))
}
