use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use uuid::Uuid;

use crate::auth::extract::AdminUser;
use crate::error::AppError;
use crate::state::AppState;

use super::dto::{CopyResponse, CreateCopyRequest, UpdateCopyStatusRequest};
use super::service;

/// `GET /api/v1/books/{book_id}/copies`（管理员）
pub async fn list(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Vec<CopyResponse>>, AppError> {
    let copies = service::list_by_book(&state.db, book_id).await?;
    Ok(Json(copies.into_iter().map(Into::into).collect()))
}

/// `POST /api/v1/books/{book_id}/copies`（管理员，入库）
pub async fn create(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(book_id): Path<Uuid>,
    Json(payload): Json<CreateCopyRequest>,
) -> Result<(StatusCode, Json<CopyResponse>), AppError> {
    let copy = service::create(&state.db, book_id, payload).await?;
    Ok((StatusCode::CREATED, Json(copy.into())))
}

/// `PATCH /api/v1/copies/{id}/status`（管理员）
pub async fn update_status(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
    Json(payload): Json<UpdateCopyStatusRequest>,
) -> Result<Json<CopyResponse>, AppError> {
    Ok(Json(service::update_status(&state.db, id, payload).await?.into()))
}
