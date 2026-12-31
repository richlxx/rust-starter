use axum::Json;
use axum::extract::State;

use crate::auth::extract::AdminUser;
use crate::error::AppError;
use crate::state::AppState;

use super::dto::StatsOverviewResponse;
use super::service;

/// `GET /api/v1/admin/stats/overview`（管理员）：实时计数 + 最近 7 天每日统计。
#[utoipa::path(
    get,
    path = "/api/v1/admin/stats/overview",
    tag = "stats",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "运营总览（实时计数与最近 7 天每日聚合）", body = StatsOverviewResponse),
        (status = 403, description = "需要管理员权限", body = crate::error::ErrorResponse),
    )
)]
pub async fn overview(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<StatsOverviewResponse>, AppError> {
    Ok(Json(service::overview(&state).await?))
}
