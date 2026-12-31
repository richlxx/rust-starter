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
pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<BookListQuery>,
) -> Result<Json<PageResponse<BookResponse>>, AppError> {
    Ok(Json(service::list(&state, query).await?))
}

/// `GET /api/v1/books/hot?limit=10` —— 热门图书榜（带缓存）
pub async fn hot(
    State(state): State<AppState>,
    Query(query): Query<HotBooksQuery>,
) -> Result<Json<Vec<BookResponse>>, AppError> {
    Ok(Json(service::hot(&state, query).await?))
}

/// `GET /api/v1/books/{id}`
pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<BookResponse>, AppError> {
    Ok(Json(service::get(&state, id).await?))
}

/// `POST /api/v1/books`（管理员）
pub async fn create(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(payload): Json<CreateBookRequest>,
) -> Result<(StatusCode, Json<BookResponse>), AppError> {
    let book = service::create(&state, payload).await?;
    Ok((StatusCode::CREATED, Json(book)))
}

/// `PUT /api/v1/books/{id}`（管理员）
pub async fn update(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
    Json(payload): Json<UpdateBookRequest>,
) -> Result<Json<BookResponse>, AppError> {
    Ok(Json(service::update(&state, id, payload).await?))
}

/// `DELETE /api/v1/books/{id}`（管理员）
pub async fn delete(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    service::delete(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/books/{id}/cover`（管理员，multipart/form-data，字段名 `file`）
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
