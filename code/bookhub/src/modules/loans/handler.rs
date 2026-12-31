use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use uuid::Uuid;

use crate::auth::extract::{AdminUser, AuthUser};
use crate::error::AppError;
use crate::pagination::PageResponse;
use crate::state::AppState;

use super::dto::{BorrowRequest, LoanListQuery, LoanResponse};
use super::repo::LoanFilter;
use super::service;

/// `POST /api/v1/loans` —— 借书
pub async fn borrow(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(payload): Json<BorrowRequest>,
) -> Result<(StatusCode, Json<LoanResponse>), AppError> {
    let loan = service::borrow_book(&state, auth.id, payload).await?;
    Ok((StatusCode::CREATED, Json(loan)))
}

/// `POST /api/v1/loans/{id}/return` —— 还书
pub async fn return_loan(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<LoanResponse>, AppError> {
    Ok(Json(service::return_loan(&state, &auth, id).await?))
}

/// `POST /api/v1/loans/{id}/renew` —— 续借
pub async fn renew(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<LoanResponse>, AppError> {
    Ok(Json(service::renew_loan(&state, &auth, id).await?))
}

/// `GET /api/v1/users/me/loans` —— 我的借阅
pub async fn list_mine(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<LoanListQuery>,
) -> Result<Json<PageResponse<LoanResponse>>, AppError> {
    let filter = LoanFilter {
        user_id: Some(auth.id),
        book_id: query.book_id,
        status: query.status.as_deref(),
    };
    Ok(Json(service::list_loans(&state, filter, &query).await?))
}

/// `GET /api/v1/loans` —— 借阅列表（管理员）
pub async fn admin_list(
    State(state): State<AppState>,
    _admin: AdminUser,
    Query(query): Query<LoanListQuery>,
) -> Result<Json<PageResponse<LoanResponse>>, AppError> {
    let filter = LoanFilter {
        user_id: query.user_id,
        book_id: query.book_id,
        status: query.status.as_deref(),
    };
    Ok(Json(service::list_loans(&state, filter, &query).await?))
}
