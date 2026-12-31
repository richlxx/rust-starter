use axum::Json;
use axum::extract::{Query, State};

use crate::auth::extract::AdminUser;
use crate::error::AppError;
use crate::pagination::PageResponse;
use crate::state::AppState;

use super::dto::{AuditLogQuery, AuditLogResponse};
use super::service;

/// `GET /api/v1/admin/audit-logs?actor_id=&action=&resource_type=&page=&page_size=`（管理员）
#[utoipa::path(
    get,
    path = "/api/v1/admin/audit-logs",
    tag = "audit",
    security(("bearer_auth" = [])),
    params(AuditLogQuery),
    responses(
        (status = 200, description = "审计日志分页列表（按时间倒序）", body = crate::pagination::PageResponse<AuditLogResponse>),
        (status = 403, description = "需要管理员权限", body = crate::error::ErrorResponse),
    )
)]
pub async fn list(
    State(state): State<AppState>,
    _admin: AdminUser,
    Query(query): Query<AuditLogQuery>,
) -> Result<Json<PageResponse<AuditLogResponse>>, AppError> {
    Ok(Json(service::list(&state, &query).await?))
}
