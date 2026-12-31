use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use uuid::Uuid;

use crate::auth::extract::{AdminUser, AuthUser};
use crate::error::AppError;
use crate::pagination::PageResponse;
use crate::state::AppState;

use super::dto::{CreateReservationRequest, ReservationListQuery, ReservationResponse};
use super::repo::ReservationFilter;
use super::service;

/// `POST /api/v1/reservations` —— 预约图书（排入等待队列）
pub async fn create(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(payload): Json<CreateReservationRequest>,
) -> Result<(StatusCode, Json<ReservationResponse>), AppError> {
    let reservation = service::create(&state, &auth, payload).await?;
    Ok((StatusCode::CREATED, Json(reservation)))
}

/// `POST /api/v1/reservations/{id}/cancel` —— 取消预约
pub async fn cancel(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<ReservationResponse>, AppError> {
    Ok(Json(service::cancel(&state, &auth, id).await?))
}

/// `GET /api/v1/users/me/reservations` —— 我的预约
pub async fn list_mine(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<ReservationListQuery>,
) -> Result<Json<PageResponse<ReservationResponse>>, AppError> {
    let filter = ReservationFilter {
        book_id: query.book_id,
        user_id: Some(auth.id),
        status: query.status.as_deref(),
    };
    Ok(Json(service::list_reservations(&state, filter, &query).await?))
}

/// `GET /api/v1/reservations` —— 预约列表（管理员）
pub async fn admin_list(
    State(state): State<AppState>,
    _admin: AdminUser,
    Query(query): Query<ReservationListQuery>,
) -> Result<Json<PageResponse<ReservationResponse>>, AppError> {
    let filter = ReservationFilter {
        book_id: query.book_id,
        user_id: query.user_id,
        status: query.status.as_deref(),
    };
    Ok(Json(service::list_reservations(&state, filter, &query).await?))
}
