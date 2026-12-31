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
#[utoipa::path(
    get,
    path = "/api/v1/categories",
    tag = "categories",
    responses((status = 200, description = "分类列表", body = Vec<CategoryResponse>))
)]
pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<CategoryResponse>>, AppError> {
    let categories = service::list(&state.db).await?;
    Ok(Json(categories.into_iter().map(Into::into).collect()))
}

/// `GET /api/v1/categories/{id}`
#[utoipa::path(
    get,
    path = "/api/v1/categories/{id}",
    tag = "categories",
    params(("id" = Uuid, Path, description = "分类 id")),
    responses(
        (status = 200, description = "分类详情", body = CategoryResponse),
        (status = 404, description = "分类不存在", body = crate::error::ErrorResponse),
    )
)]
pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<CategoryResponse>, AppError> {
    Ok(Json(service::get(&state.db, id).await?.into()))
}

/// `POST /api/v1/categories`（管理员）
#[utoipa::path(
    post,
    path = "/api/v1/categories",
    tag = "categories",
    security(("bearer_auth" = [])),
    request_body = CreateCategoryRequest,
    responses(
        (status = 201, description = "创建成功", body = CategoryResponse),
        (status = 400, description = "参数校验失败", body = crate::error::ErrorResponse),
        (status = 409, description = "分类名已存在（CATEGORY_TAKEN）", body = crate::error::ErrorResponse),
    )
)]
pub async fn create(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(payload): Json<CreateCategoryRequest>,
) -> Result<(StatusCode, Json<CategoryResponse>), AppError> {
    let category = service::create(&state.db, payload).await?;
    Ok((StatusCode::CREATED, Json(category.into())))
}

/// `PUT /api/v1/categories/{id}`（管理员）
#[utoipa::path(
    put,
    path = "/api/v1/categories/{id}",
    tag = "categories",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "分类 id")),
    request_body = UpdateCategoryRequest,
    responses(
        (status = 200, description = "更新成功", body = CategoryResponse),
        (status = 404, description = "分类不存在", body = crate::error::ErrorResponse),
        (status = 409, description = "分类名已存在", body = crate::error::ErrorResponse),
    )
)]
pub async fn update(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
    Json(payload): Json<UpdateCategoryRequest>,
) -> Result<Json<CategoryResponse>, AppError> {
    Ok(Json(service::update(&state.db, id, payload).await?.into()))
}

/// `DELETE /api/v1/categories/{id}`（管理员）
#[utoipa::path(
    delete,
    path = "/api/v1/categories/{id}",
    tag = "categories",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "分类 id")),
    responses(
        (status = 204, description = "删除成功"),
        (status = 404, description = "分类不存在", body = crate::error::ErrorResponse),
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
