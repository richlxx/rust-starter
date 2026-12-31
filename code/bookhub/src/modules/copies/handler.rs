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
#[utoipa::path(
    get,
    path = "/api/v1/books/{book_id}/copies",
    tag = "copies",
    security(("bearer_auth" = [])),
    params(("book_id" = Uuid, Path, description = "图书 id")),
    responses(
        (status = 200, description = "副本列表", body = Vec<CopyResponse>),
        (status = 404, description = "图书不存在", body = crate::error::ErrorResponse),
    )
)]
pub async fn list(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Vec<CopyResponse>>, AppError> {
    let copies = service::list_by_book(&state.db, book_id).await?;
    Ok(Json(copies.into_iter().map(Into::into).collect()))
}

/// `POST /api/v1/books/{book_id}/copies`（管理员，入库）
#[utoipa::path(
    post,
    path = "/api/v1/books/{book_id}/copies",
    tag = "copies",
    security(("bearer_auth" = [])),
    params(("book_id" = Uuid, Path, description = "图书 id")),
    request_body = CreateCopyRequest,
    responses(
        (status = 201, description = "入库成功", body = CopyResponse),
        (status = 400, description = "条码校验失败", body = crate::error::ErrorResponse),
        (status = 404, description = "图书不存在", body = crate::error::ErrorResponse),
        (status = 409, description = "条码已存在（BARCODE_TAKEN）", body = crate::error::ErrorResponse),
    )
)]
pub async fn create(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(book_id): Path<Uuid>,
    Json(payload): Json<CreateCopyRequest>,
) -> Result<(StatusCode, Json<CopyResponse>), AppError> {
    let copy = service::create(&state, book_id, payload).await?;
    Ok((StatusCode::CREATED, Json(copy.into())))
}

/// `PATCH /api/v1/copies/{id}/status`（管理员）
#[utoipa::path(
    patch,
    path = "/api/v1/copies/{id}/status",
    tag = "copies",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "副本 id")),
    request_body = UpdateCopyStatusRequest,
    responses(
        (status = 200, description = "状态更新成功", body = CopyResponse),
        (status = 400, description = "状态只能是 available / lost / repair", body = crate::error::ErrorResponse),
        (status = 404, description = "副本不存在", body = crate::error::ErrorResponse),
        (status = 409, description = "副本借出中（COPY_HAS_OPEN_LOAN）", body = crate::error::ErrorResponse),
    )
)]
pub async fn update_status(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
    Json(payload): Json<UpdateCopyStatusRequest>,
) -> Result<Json<CopyResponse>, AppError> {
    Ok(Json(
        service::update_status(&state, id, payload).await?.into(),
    ))
}
