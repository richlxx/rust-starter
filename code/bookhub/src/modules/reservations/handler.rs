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
#[utoipa::path(
    post,
    path = "/api/v1/reservations",
    tag = "reservations",
    security(("bearer_auth" = [])),
    request_body = CreateReservationRequest,
    responses(
        (status = 201, description = "预约创建成功（waiting，queue_position 为排队序号）", body = ReservationResponse),
        (status = 404, description = "图书不存在", body = crate::error::ErrorResponse),
        (status = 409, description = "ALREADY_BORROWED / ALREADY_RESERVED / COPIES_AVAILABLE", body = crate::error::ErrorResponse),
    )
)]
pub async fn create(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(payload): Json<CreateReservationRequest>,
) -> Result<(StatusCode, Json<ReservationResponse>), AppError> {
    let reservation = service::create(&state, &auth, payload).await?;
    Ok((StatusCode::CREATED, Json(reservation)))
}

/// `POST /api/v1/reservations/{id}/cancel` —— 取消预约
#[utoipa::path(
    post,
    path = "/api/v1/reservations/{id}/cancel",
    tag = "reservations",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "预约 id")),
    responses(
        (status = 200, description = "取消成功（ready 被取消时名额顺延给队首）", body = ReservationResponse),
        (status = 403, description = "只能取消自己的预约", body = crate::error::ErrorResponse),
        (status = 404, description = "预约不存在", body = crate::error::ErrorResponse),
        (status = 409, description = "预约已结束（INVALID_RESERVATION_STATUS）", body = crate::error::ErrorResponse),
    )
)]
pub async fn cancel(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<ReservationResponse>, AppError> {
    Ok(Json(service::cancel(&state, &auth, id).await?))
}

/// `GET /api/v1/users/me/reservations` —— 我的预约
#[utoipa::path(
    get,
    path = "/api/v1/users/me/reservations",
    tag = "reservations",
    security(("bearer_auth" = [])),
    params(ReservationListQuery),
    responses((status = 200, description = "我的预约分页列表", body = crate::pagination::PageResponse<ReservationResponse>))
)]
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
    Ok(Json(
        service::list_reservations(&state, filter, &query).await?,
    ))
}

/// `GET /api/v1/reservations` —— 预约列表（管理员）
#[utoipa::path(
    get,
    path = "/api/v1/reservations",
    tag = "reservations",
    security(("bearer_auth" = [])),
    params(ReservationListQuery),
    responses(
        (status = 200, description = "预约分页列表", body = crate::pagination::PageResponse<ReservationResponse>),
        (status = 403, description = "需要管理员权限", body = crate::error::ErrorResponse),
    )
)]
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
    Ok(Json(
        service::list_reservations(&state, filter, &query).await?,
    ))
}
