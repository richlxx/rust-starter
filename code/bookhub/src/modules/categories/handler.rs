use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use uuid::Uuid;

use crate::auth::extract::AdminUser;
use crate::error::AppError;
use crate::state::AppState;

use super::dto::{CategoryResponse, CreateCategoryRequest, UpdateCategoryRequest};
use super::service;

/// `GET /api/v1/categories`
pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<CategoryResponse>>, AppError> {
    let categories = service::list(&state.db).await?;
    Ok(Json(categories.into_iter().map(Into::into).collect()))
}

/// `GET /api/v1/categories/{id}`
pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<CategoryResponse>, AppError> {
    Ok(Json(service::get(&state.db, id).await?.into()))
}

/// `POST /api/v1/categories`（管理员）
pub async fn create(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(payload): Json<CreateCategoryRequest>,
) -> Result<(StatusCode, Json<CategoryResponse>), AppError> {
    let category = service::create(&state.db, payload).await?;
    Ok((StatusCode::CREATED, Json(category.into())))
}

/// `PUT /api/v1/categories/{id}`（管理员）
pub async fn update(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
    Json(payload): Json<UpdateCategoryRequest>,
) -> Result<Json<CategoryResponse>, AppError> {
    Ok(Json(service::update(&state.db, id, payload).await?.into()))
}

/// `DELETE /api/v1/categories/{id}`（管理员）
pub async fn delete(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    service::delete(&state.db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
