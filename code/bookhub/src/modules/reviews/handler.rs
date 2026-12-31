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
#[utoipa::path(
    get,
    path = "/api/v1/books/{book_id}/reviews",
    tag = "reviews",
    params(
        ("book_id" = Uuid, Path, description = "图书 id"),
        ReviewListQuery
    ),
    responses(
        (status = 200, description = "评价分页列表（按时间倒序）", body = crate::pagination::PageResponse<ReviewResponse>),
        (status = 404, description = "图书不存在", body = crate::error::ErrorResponse),
    )
)]
pub async fn list_by_book(
    State(state): State<AppState>,
    Path(book_id): Path<Uuid>,
    Query(query): Query<ReviewListQuery>,
) -> Result<Json<PageResponse<ReviewResponse>>, AppError> {
    Ok(Json(service::list_by_book(&state, book_id, &query).await?))
}

/// `POST /api/v1/books/{book_id}/reviews` —— 发表评价
#[utoipa::path(
    post,
    path = "/api/v1/books/{book_id}/reviews",
    tag = "reviews",
    security(("bearer_auth" = [])),
    params(("book_id" = Uuid, Path, description = "图书 id")),
    request_body = CreateReviewRequest,
    responses(
        (status = 201, description = "评价创建成功（同步更新图书评分聚合）", body = ReviewResponse),
        (status = 400, description = "评分或内容校验失败", body = crate::error::ErrorResponse),
        (status = 404, description = "图书不存在", body = crate::error::ErrorResponse),
        (status = 409, description = "已评价过这本书（ALREADY_REVIEWED）", body = crate::error::ErrorResponse),
    )
)]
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
#[utoipa::path(
    put,
    path = "/api/v1/reviews/{id}",
    tag = "reviews",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "评价 id")),
    request_body = UpdateReviewRequest,
    responses(
        (status = 200, description = "评价更新成功", body = ReviewResponse),
        (status = 403, description = "只能修改自己的评价", body = crate::error::ErrorResponse),
        (status = 404, description = "评价不存在", body = crate::error::ErrorResponse),
    )
)]
pub async fn update(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(payload): Json<UpdateReviewRequest>,
) -> Result<Json<ReviewResponse>, AppError> {
    Ok(Json(service::update(&state, &auth, id, payload).await?))
}

/// `DELETE /api/v1/reviews/{id}` —— 删除评价（本人或管理员）
#[utoipa::path(
    delete,
    path = "/api/v1/reviews/{id}",
    tag = "reviews",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "评价 id")),
    responses(
        (status = 204, description = "删除成功"),
        (status = 403, description = "只能删除自己的评价", body = crate::error::ErrorResponse),
        (status = 404, description = "评价不存在", body = crate::error::ErrorResponse),
    )
)]
pub async fn delete(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    service::delete(&state, &auth, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
