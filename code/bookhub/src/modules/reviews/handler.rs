use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use uuid::Uuid;

use crate::auth::extract::AuthUser;
use crate::error::AppError;
use crate::pagination::PageResponse;
use crate::state::AppState;

use super::dto::{
    CreateReviewRequest, ReviewListQuery, ReviewResponse, UpdateReviewRequest,
};
use super::service;

/// `GET /api/v1/books/{book_id}/reviews` —— 某本书的评价列表（公开）
pub async fn list_by_book(
    State(state): State<AppState>,
    Path(book_id): Path<Uuid>,
    Query(query): Query<ReviewListQuery>,
) -> Result<Json<PageResponse<ReviewResponse>>, AppError> {
    Ok(Json(service::list_by_book(&state, book_id, &query).await?))
}

/// `POST /api/v1/books/{book_id}/reviews` —— 发表评价
pub async fn create(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(book_id): Path<Uuid>,
    Json(payload): Json<CreateReviewRequest>,
) -> Result<(StatusCode, Json<ReviewResponse>), AppError> {
    let review = service::create(&state, &auth, book_id, payload).await?;
    Ok((StatusCode::CREATED, Json(review)))
}

/// `PUT /api/v1/reviews/{id}` —— 修改自己的评价
pub async fn update(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(payload): Json<UpdateReviewRequest>,
) -> Result<Json<ReviewResponse>, AppError> {
    Ok(Json(service::update(&state, &auth, id, payload).await?))
}

/// `DELETE /api/v1/reviews/{id}` —— 删除评价（本人或管理员）
pub async fn delete(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    service::delete(&state, &auth, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
