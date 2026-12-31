use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::extract::AdminUser;
use crate::error::AppError;
use crate::state::AppState;

use super::dto::{AuthorResponse, CreateAuthorRequest, UpdateAuthorRequest};
use super::service;

#[derive(Debug, Deserialize)]
pub struct AuthorListQuery {
    pub keyword: Option<String>,
}

/// `GET /api/v1/authors`
pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<AuthorListQuery>,
) -> Result<Json<Vec<AuthorResponse>>, AppError> {
    let authors = service::list(&state.db, query.keyword.as_deref()).await?;
    Ok(Json(authors.into_iter().map(Into::into).collect()))
}

/// `GET /api/v1/authors/{id}`
pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<AuthorResponse>, AppError> {
    Ok(Json(service::get(&state.db, id).await?.into()))
}

/// `POST /api/v1/authors`（管理员）
pub async fn create(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(payload): Json<CreateAuthorRequest>,
) -> Result<(StatusCode, Json<AuthorResponse>), AppError> {
    let author = service::create(&state.db, payload).await?;
    Ok((StatusCode::CREATED, Json(author.into())))
}

/// `PUT /api/v1/authors/{id}`（管理员）
pub async fn update(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
    Json(payload): Json<UpdateAuthorRequest>,
) -> Result<Json<AuthorResponse>, AppError> {
    Ok(Json(service::update(&state.db, id, payload).await?.into()))
}

/// `DELETE /api/v1/authors/{id}`（管理员）
pub async fn delete(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    service::delete(&state.db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
