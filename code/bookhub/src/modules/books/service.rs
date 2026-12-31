//! 图书业务规则：校验、错误映射、封面上传（魔数校验 + 随机文件名）。

use std::path::PathBuf;
use std::time::Duration;

use uuid::Uuid;
use validator::Validate;

use crate::cache;
use crate::error::AppError;
use crate::pagination::PageResponse;
use crate::state::AppState;

use super::dto::{
    BookListQuery, BookResponse, CreateBookRequest, HotBooksQuery, UpdateBookRequest,
};
use super::repo::{self, NewBook};

const MAX_COVER_BYTES: usize = 2 * 1024 * 1024;

pub async fn list(
    state: &AppState,
    query: BookListQuery,
) -> Result<PageResponse<BookResponse>, AppError> {
    repo::list(&state.db, &query)
        .await
        .map_err(AppError::Database)
}

/// 图书详情：cache-aside 读取，带负缓存（防穿透）、重建互斥锁（防击穿）与 TTL 抖动（防雪崩）。
pub async fn get(state: &AppState, id: Uuid) -> Result<BookResponse, AppError> {
    let key = cache::book_detail_key(id);

    // 1. 读缓存：正缓存直接返回；负缓存（"null"）返回 404
    match cache::get(&state.redis, &key).await {
        Ok(Some(raw)) => match serde_json::from_str::<Option<BookResponse>>(&raw) {
            Ok(Some(book)) => return Ok(book),
            Ok(None) => return Err(AppError::NotFound(format!("图书 {id} 不存在"))),
            Err(err) => {
                tracing::warn!(error = ?err, book_id = %id, "图书缓存反序列化失败，回源数据库");
            }
        },
        Ok(None) => {}
        Err(err) => tracing::warn!(error = ?err, book_id = %id, "读取图书缓存失败，降级查库"),
    }

    // 2. 未命中：用 SET NX PX 抢“重建锁”，同一时刻只放一个请求回源
    let lock_key = cache::book_detail_lock_key(id);
    let lock_token = Uuid::new_v4().simple().to_string();
    let acquired = cache::set_nx_px(
        &state.redis,
        &lock_key,
        &lock_token,
        cache::CACHE_LOCK_TTL_MS,
    )
    .await
    .unwrap_or(false);

    if !acquired {
        // 其他请求正在重建：短暂等待后重读缓存，最多 3 次
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_millis(40)).await;
            if let Ok(Some(raw)) = cache::get(&state.redis, &key).await {
                match serde_json::from_str::<Option<BookResponse>>(&raw) {
                    Ok(Some(book)) => return Ok(book),
                    Ok(None) => return Err(AppError::NotFound(format!("图书 {id} 不存在"))),
                    Err(_) => break,
                }
            }
        }
        // 仍未等到：直接查库降级返回，不回填缓存（避免惊群写放大）
        return repo::find_view(&state.db, id)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("图书 {id} 不存在")));
    }

    // 3. 持有重建锁：查库并回填（存在 → 正缓存 + 抖动 TTL；不存在 → 负缓存）
    let book = repo::find_view(&state.db, id).await;
    if let Ok(found) = &book {
        let fill = match found {
            Some(book) => match serde_json::to_string(&Some(book)) {
                Ok(raw) => {
                    cache::set_ex(
                        &state.redis,
                        &key,
                        &raw,
                        cache::jittered_ttl(
                            cache::BOOK_DETAIL_TTL_SECS,
                            cache::BOOK_DETAIL_TTL_JITTER_SECS,
                        ),
                    )
                    .await
                }
                Err(err) => {
                    tracing::warn!(error = ?err, book_id = %id, "图书缓存序列化失败");
                    Ok(())
                }
            },
            None => {
                cache::set_ex(
                    &state.redis,
                    &key,
                    cache::MISSING_MARKER,
                    cache::BOOK_MISSING_TTL_SECS,
                )
                .await
            }
        };
        if let Err(err) = fill {
            tracing::warn!(error = ?err, book_id = %id, "回填图书缓存失败");
        }
    }
    // 无论查库成功与否都要释放重建锁（简化版直接 DEL；用 token 校验的 Lua 版本见第 19 章）
    if let Err(err) = cache::del(&state.redis, &lock_key).await {
        tracing::warn!(error = ?err, book_id = %id, "释放图书缓存重建锁失败");
    }

    book?.ok_or_else(|| AppError::NotFound(format!("图书 {id} 不存在")))
}

/// 热门图书榜：整体缓存 JSON，TTL 5 分钟 + 抖动；榜单允许适度滞后，不做写路径失效。
pub async fn hot(state: &AppState, query: HotBooksQuery) -> Result<Vec<BookResponse>, AppError> {
    let limit = query.normalized_limit();
    let key = cache::hot_books_key(limit as usize);
    if let Ok(Some(raw)) = cache::get(&state.redis, &key).await
        && let Ok(books) = serde_json::from_str::<Vec<BookResponse>>(&raw)
    {
        return Ok(books);
    }

    let books = repo::hot(&state.db, limit).await?;
    match serde_json::to_string(&books) {
        Ok(raw) => {
            let ttl =
                cache::jittered_ttl(cache::HOT_BOOKS_TTL_SECS, cache::HOT_BOOKS_TTL_JITTER_SECS);
            if let Err(err) = cache::set_ex(&state.redis, &key, &raw, ttl).await {
                tracing::warn!(error = ?err, "写入热门图书缓存失败");
            }
        }
        Err(err) => tracing::warn!(error = ?err, "热门图书序列化失败"),
    }
    Ok(books)
}

pub async fn create(
    state: &AppState,
    payload: CreateBookRequest,
) -> Result<BookResponse, AppError> {
    payload.validate()?;
    validate_year(payload.published_year)?;

    let id = Uuid::now_v7();
    let description = payload.description.unwrap_or_default();
    repo::insert(
        &state.db,
        NewBook {
            id,
            isbn: payload
                .isbn
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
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
    // 先更新数据库，再删除缓存（下一章/本节讨论的 Cache-Aside 失效顺序）
    cache::invalidate_book(&state.redis, id).await;
    get(state, id).await
}

pub async fn delete(state: &AppState, id: Uuid) -> Result<(), AppError> {
    match repo::delete(&state.db, id).await {
        Ok(true) => {
            cache::invalidate_book(&state.redis, id).await;
            Ok(())
        }
        Ok(false) => Err(AppError::NotFound(format!("图书 {id} 不存在"))),
        Err(err) => {
            if let sqlx::Error::Database(db_err) = &err
                && db_err.code().as_deref() == Some("23503")
            {
                return Err(AppError::conflict(
                    "BOOK_HAS_LOANS",
                    "图书存在关联借阅，无法删除",
                ));
            }
            Err(map_book_error(err))
        }
    }
}

/// 保存封面：检查大小与文件魔数（不信任扩展名与 Content-Type），随机文件名写入磁盘。
pub async fn save_cover(
    state: &AppState,
    id: Uuid,
    bytes: &[u8],
) -> Result<BookResponse, AppError> {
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
    cache::invalidate_book(&state.redis, id).await;
    get(state, id).await
}

fn validate_year(year: Option<i16>) -> Result<(), AppError> {
    if let Some(year) = year
        && !(1000..=2100).contains(&year)
    {
        return Err(AppError::bad_request(
            "INVALID_YEAR",
            "出版年份需在 1000~2100 之间",
        ));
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
