use crate::error::AppError;
use crate::pagination::PageResponse;
use crate::state::AppState;

use super::dto::{AuditLogQuery, AuditLogResponse};
use super::model::NewAuditLog;
use super::repo::{self, AuditFilter};

pub async fn record(state: &AppState, entry: NewAuditLog) -> Result<(), AppError> {
    repo::insert(&state.db, &entry).await?;
    Ok(())
}

pub async fn list(
    state: &AppState,
    query: &AuditLogQuery,
) -> Result<PageResponse<AuditLogResponse>, AppError> {
    let action = query
        .action
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let resource_type = query
        .resource_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let filter = AuditFilter {
        actor_id: query.actor_id,
        action,
        resource_type,
    };
    let pagination = query.pagination();
    let (page, page_size) = pagination.normalized();
    let data = repo::list(&state.db, &filter, page, page_size).await?;
    Ok(PageResponse {
        items: data.items.into_iter().map(Into::into).collect(),
        total: data.total,
        page: data.page,
        page_size: data.page_size,
    })
}
