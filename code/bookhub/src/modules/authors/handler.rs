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
#[utoipa::path(
    get,
    path = "/api/v1/authors",
    tag = "authors",
    params(("keyword" = Option<String>, Query, description = "按作者名模糊搜索")),
    responses((status = 200, description = "作者列表", body = Vec<AuthorResponse>))
)]
pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<AuthorListQuery>,
) -> Result<Json<Vec<AuthorResponse>>, AppError> {
    let authors = service::list(&state.db, query.keyword.as_deref()).await?;
    Ok(Json(authors.into_iter().map(Into::into).collect()))
}

/// `GET /api/v1/authors/{id}`
#[utoipa::path(
    get,
    path = "/api/v1/authors/{id}",
    tag = "authors",
    params(("id" = Uuid, Path, description = "作者 id")),
    responses(
        (status = 200, description = "作者详情", body = AuthorResponse),
        (status = 404, description = "作者不存在", body = crate::error::ErrorResponse),
    )
)]
pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<AuthorResponse>, AppError> {
    Ok(Json(service::get(&state.db, id).await?.into()))
}

/// `POST /api/v1/authors`（管理员）
#[utoipa::path(
    post,
    path = "/api/v1/authors",
    tag = "authors",
    security(("bearer_auth" = [])),
    request_body = CreateAuthorRequest,
    responses(
        (status = 201, description = "创建成功", body = AuthorResponse),
        (status = 400, description = "参数校验失败", body = crate::error::ErrorResponse),
        (status = 401, description = "未认证", body = crate::error::ErrorResponse),
        (status = 403, description = "需要管理员权限", body = crate::error::ErrorResponse),
    )
)]
pub async fn create(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(payload): Json<CreateAuthorRequest>,
) -> Result<(StatusCode, Json<AuthorResponse>), AppError> {
    let author = service::create(&state.db, payload).await?;
    Ok((StatusCode::CREATED, Json(author.into())))
}

/// `PUT /api/v1/authors/{id}`（管理员）
#[utoipa::path(
    put,
    path = "/api/v1/authors/{id}",
    tag = "authors",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "作者 id")),
    request_body = UpdateAuthorRequest,
    responses(
        (status = 200, description = "更新成功", body = AuthorResponse),
        (status = 404, description = "作者不存在", body = crate::error::ErrorResponse),
    )
)]
pub async fn update(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
    Json(payload): Json<UpdateAuthorRequest>,
) -> Result<Json<AuthorResponse>, AppError> {
    Ok(Json(service::update(&state.db, id, payload).await?.into()))
}

/// `DELETE /api/v1/authors/{id}`（管理员）
#[utoipa::path(
    delete,
    path = "/api/v1/authors/{id}",
    tag = "authors",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "作者 id")),
    responses(
        (status = 204, description = "删除成功"),
        (status = 404, description = "作者不存在", body = crate::error::ErrorResponse),
        (status = 409, description = "作者名下仍有图书（AUTHOR_IN_USE）", body = crate::error::ErrorResponse),
    )
)]
pub async fn delete(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    service::delete(&state.db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
