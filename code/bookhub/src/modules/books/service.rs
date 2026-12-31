//! 图书业务规则：校验、错误映射、封面上传（魔数校验 + 随机文件名）。

use std::path::PathBuf;

use uuid::Uuid;
use validator::Validate;

use crate::error::AppError;
use crate::pagination::PageResponse;
use crate::state::AppState;

use super::dto::{BookListQuery, BookResponse, CreateBookRequest, UpdateBookRequest};
use super::repo::{self, NewBook};

const MAX_COVER_BYTES: usize = 2 * 1024 * 1024;

pub async fn list(state: &AppState, query: BookListQuery) -> Result<PageResponse<BookResponse>, AppError> {
    repo::list(&state.db, &query).await.map_err(AppError::Database)
}

pub async fn get(state: &AppState, id: Uuid) -> Result<BookResponse, AppError> {
    repo::find_view(&state.db, id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("图书 {id} 不存在")))
}

pub async fn create(state: &AppState, payload: CreateBookRequest) -> Result<BookResponse, AppError> {
    payload.validate()?;
    validate_year(payload.published_year)?;

    let id = Uuid::now_v7();
    let description = payload.description.unwrap_or_default();
    repo::insert(
        &state.db,
        NewBook {
            id,
            isbn: payload.isbn.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            title: payload.title.trim(),
            author_id: payload.author_id,
            category_id: payload.category_id,
            publisher: payload.publisher.as_deref().map(str::trim),
            published_year: payload.published_year,
            description: description.trim(),
        },
    )
    .await
    .map_err(map_book_error)?;

    get(state, id).await
}

pub async fn update(
    state: &AppState,
    id: Uuid,
    payload: UpdateBookRequest,
) -> Result<BookResponse, AppError> {
    payload.validate()?;
    validate_year(payload.published_year)?;

    let updated = repo::update(
        &state.db,
        id,
        repo::BookUpdate {
            isbn: payload.isbn.as_deref().map(str::trim),
            title: payload.title.as_deref().map(str::trim),
            author_id: payload.author_id,
            category_id: payload.category_id,
            publisher: payload.publisher.as_deref().map(str::trim),
            published_year: payload.published_year,
            description: payload.description.as_deref().map(str::trim),
        },
    )
    .await
    .map_err(map_book_error)?;

    if !updated {
        return Err(AppError::NotFound(format!("图书 {id} 不存在")));
    }
    get(state, id).await
}

pub async fn delete(state: &AppState, id: Uuid) -> Result<(), AppError> {
    match repo::delete(&state.db, id).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(AppError::NotFound(format!("图书 {id} 不存在"))),
        Err(err) => Err(map_book_error(err)),
    }
}

/// 保存封面：检查大小与文件魔数（不信任扩展名与 Content-Type），随机文件名写入磁盘。
pub async fn save_cover(state: &AppState, id: Uuid, bytes: &[u8]) -> Result<BookResponse, AppError> {
    if repo::find_view(&state.db, id).await?.is_none() {
        return Err(AppError::NotFound(format!("图书 {id} 不存在")));
    }
    if bytes.is_empty() {
        return Err(AppError::bad_request("EMPTY_FILE", "上传文件为空"));
    }
    if bytes.len() > MAX_COVER_BYTES {
        return Err(AppError::bad_request("FILE_TOO_LARGE", "封面不能超过 2MB"));
    }
    let Some(ext) = detect_image_ext(bytes) else {
        return Err(AppError::bad_request(
            "UNSUPPORTED_IMAGE",
            "仅支持 JPEG / PNG / WebP 图片",
        ));
    };

    let dir = PathBuf::from(&state.config.storage.uploads_dir);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|err| AppError::Internal(anyhow::anyhow!("创建上传目录失败: {err}")))?;

    // 随机文件名 + 固定扩展名：不使用用户提供的文件名，杜绝路径穿越与覆盖
    let file_name = format!("{}.{}", Uuid::now_v7(), ext);
    tokio::fs::write(dir.join(&file_name), bytes)
        .await
        .map_err(|err| AppError::Internal(anyhow::anyhow!("写入封面文件失败: {err}")))?;

    let cover_url = format!("/uploads/{file_name}");
    repo::set_cover(&state.db, id, &cover_url).await?;
    get(state, id).await
}

fn validate_year(year: Option<i16>) -> Result<(), AppError> {
    if let Some(year) = year {
        if !(1000..=2100).contains(&year) {
            return Err(AppError::bad_request("INVALID_YEAR", "出版年份需在 1000~2100 之间"));
        }
    }
    Ok(())
}

/// 通过文件头（魔数）判断图片类型。
pub fn detect_image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        Some("jpg")
    } else if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        Some("png")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

fn map_book_error(err: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db_err) = &err {
        if db_err.code().as_deref() == Some("23505") {
            return match db_err.constraint() {
                Some("books_isbn_key") => AppError::conflict("ISBN_TAKEN", "ISBN 已存在"),
                _ => AppError::Database(err),
            };
        }
        if db_err.code().as_deref() == Some("23503") {
            return AppError::bad_request("INVALID_REFERENCE", "作者或分类不存在");
        }
    }
    AppError::Database(err)
}
