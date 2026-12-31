use axum::Router;
use axum::routing::get;

use crate::state::AppState;

use super::handler;

pub fn router() -> Router<AppState> {
    Router::new().route("/admin/audit-logs", get(handler::list))
}
