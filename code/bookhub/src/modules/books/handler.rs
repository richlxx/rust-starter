use axum::Json;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::StatusCode;
use uuid::Uuid;

use crate::auth::extract::AdminUser;
use crate::error::AppError;
use crate::pagination::PageResponse;
use crate::state::AppState;

use super::dto::{BookListQuery, BookResponse, CreateBookRequest, HotBooksQuery, UpdateBookRequest};
use super::service;

/// `GET /api/v1/books?keyword=&author_id=&category_id=&sort=&page=&page_size=`
#[utoipa::path(
    get,
    path = "/api/v1/books",
    tag = "books",
    params(BookListQuery),
    responses((status = 200, description = "图书分页列表（搜索/过滤/排序）", body = crate::pagination::PageResponse<BookResponse>))
)]
pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<BookListQuery>,
) -> Result<Json<PageResponse<BookResponse>>, AppError> {
    Ok(Json(service::list(&state, query).await?))
}

/// `GET /api/v1/books/hot?limit=10` —— 热门图书榜（带缓存）
#[utoipa::path(
    get,
    path = "/api/v1/books/hot",
    tag = "books",
    params(HotBooksQuery),
    responses((status = 200, description = "热门图书榜（按近 30 天借阅次数排序）", body = Vec<BookResponse>))
)]
pub async fn hot(
    State(state): State<AppState>,
    Query(query): Query<HotBooksQuery>,
) -> Result<Json<Vec<BookResponse>>, AppError> {
    Ok(Json(service::hot(&state, query).await?))
}

/// `GET /api/v1/books/{id}`
#[utoipa::path(
    get,
    path = "/api/v1/books/{id}",
    tag = "books",
    params(("id" = Uuid, Path, description = "图书 id")),
    responses(
        (status = 200, description = "图书详情（缓存加速）", body = BookResponse),
        (status = 404, description = "图书不存在", body = crate::error::ErrorResponse),
    )
)]
pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<BookResponse>, AppError> {
    Ok(Json(service::get(&state, id).await?))
}

/// `POST /api/v1/books`（管理员）
#[utoipa::path(
    post,
    path = "/api/v1/books",
    tag = "books",
    security(("bearer_auth" = [])),
    request_body = CreateBookRequest,
    responses(
        (status = 201, description = "创建成功", body = BookResponse),
        (status = 400, description = "参数校验失败（INVALID_YEAR / INVALID_REFERENCE）", body = crate::error::ErrorResponse),
        (status = 409, description = "ISBN 已存在", body = crate::error::ErrorResponse),
    )
)]
pub async fn create(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(payload): Json<CreateBookRequest>,
) -> Result<(StatusCode, Json<BookResponse>), AppError> {
    let book = service::create(&state, payload).await?;
    Ok((StatusCode::CREATED, Json(book)))
}

/// `PUT /api/v1/books/{id}`（管理员）
#[utoipa::path(
    put,
    path = "/api/v1/books/{id}",
    tag = "books",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "图书 id")),
    request_body = UpdateBookRequest,
    responses(
        (status = 200, description = "更新成功", body = BookResponse),
        (status = 404, description = "图书不存在", body = crate::error::ErrorResponse),
        (status = 409, description = "ISBN 已存在", body = crate::error::ErrorResponse),
    )
)]
pub async fn update(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
    Json(payload): Json<UpdateBookRequest>,
) -> Result<Json<BookResponse>, AppError> {
    Ok(Json(service::update(&state, id, payload).await?))
}

/// `DELETE /api/v1/books/{id}`（管理员）
#[utoipa::path(
    delete,
    path = "/api/v1/books/{id}",
    tag = "books",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "图书 id")),
    responses(
        (status = 204, description = "删除成功"),
        (status = 404, description = "图书不存在", body = crate::error::ErrorResponse),
        (status = 409, description = "图书存在关联借阅（BOOK_HAS_LOANS）", body = crate::error::ErrorResponse),
    )
)]
pub async fn delete(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    service::delete(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/books/{id}/cover`（管理员，multipart/form-data，字段名 `file`）
#[utoipa::path(
    post,
    path = "/api/v1/books/{id}/cover",
    tag = "books",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "图书 id")),
    request_body(content = String, content_type = "multipart/form-data", description = "表单字段 file：JPEG / PNG / WebP 图片，最大 2MB（按魔数校验）"),
    responses(
        (status = 200, description = "上传成功，返回更新后的图书", body = BookResponse),
        (status = 400, description = "文件为空/过大/不是受支持的图片", body = crate::error::ErrorResponse),
        (status = 404, description = "图书不存在", body = crate::error::ErrorResponse),
    )
)]
pub async fn upload_cover(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
    mut multipart: Multipart,
) -> Result<Json<BookResponse>, AppError> {
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|err| AppError::bad_request("INVALID_MULTIPART", format!("解析上传内容失败: {err}")))?
    {
        if field.name() != Some("file") {
            continue;
        }
        let bytes = field
            .bytes()
            .await
            .map_err(|err| AppError::bad_request("INVALID_MULTIPART", format!("读取上传内容失败: {err}")))?;
        let book = service::save_cover(&state, id, &bytes).await?;
        return Ok(Json(book));
    }
    Err(AppError::bad_request("MISSING_FILE", "缺少文件字段 file"))
}
