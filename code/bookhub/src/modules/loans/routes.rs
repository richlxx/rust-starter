use axum::Router;
use axum::routing::{get, post};

use crate::state::AppState;

use super::handler;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/loans", get(handler::admin_list).post(handler::borrow))
        .route("/loans/{id}/return", post(handler::return_loan))
        .route("/loans/{id}/renew", post(handler::renew))
        .route("/users/me/loans", get(handler::list_mine))
}
