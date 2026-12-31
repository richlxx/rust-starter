use sqlx::PgPool;
use uuid::Uuid;
use validator::Validate;

use crate::cache;
use crate::error::AppError;
use crate::state::AppState;

use super::dto::{CreateCopyRequest, UpdateCopyStatusRequest};
use super::model::BookCopy;
use super::repo;

/// 管理员可以手工设置的副本状态（`borrowed` 只由借阅流程设置）。
const MANUAL_STATUSES: [&str; 3] = ["available", "lost", "repair"];

pub async fn list_by_book(pool: &PgPool, book_id: Uuid) -> Result<Vec<BookCopy>, AppError> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM books WHERE id = $1)")
        .bind(book_id)
        .fetch_one(pool)
        .await?;
    if !exists {
        return Err(AppError::NotFound(format!("图书 {book_id} 不存在")));
    }
    repo::list_by_book(pool, book_id)
        .await
        .map_err(AppError::Database)
}

pub async fn create(
    state: &AppState,
    book_id: Uuid,
    payload: CreateCopyRequest,
) -> Result<BookCopy, AppError> {
    payload.validate()?;
    let copy = repo::insert(&state.db, Uuid::now_v7(), book_id, payload.barcode.trim())
        .await
        .map_err(|err| map_copy_error(err, book_id))?;
    // 可借副本数变化了，删除图书详情缓存
    cache::invalidate_book(&state.redis, book_id).await;
    Ok(copy)
}

pub async fn update_status(
    state: &AppState,
    copy_id: Uuid,
    payload: UpdateCopyStatusRequest,
) -> Result<BookCopy, AppError> {
    let status = payload.status.trim();
    if !MANUAL_STATUSES.contains(&status) {
        return Err(AppError::bad_request(
            "INVALID_STATUS",
            "状态只能是 available / lost / repair（borrowed 由借阅流程维护）",
        ));
    }

    let mut tx = state.db.begin().await?;
    let Some(copy) = repo::find_for_update(&mut tx, copy_id).await? else {
        return Err(AppError::NotFound(format!("副本 {copy_id} 不存在")));
    };

    // 借出中的副本不允许手工改状态：必须先在借阅流程归还，避免账实不符
    if copy.status == "borrowed" || repo::has_open_loan(&mut tx, copy_id).await? {
        return Err(AppError::conflict(
            "COPY_HAS_OPEN_LOAN",
            "副本借出中，请先归还再修改状态",
        ));
    }

    let updated = repo::update_status(&mut tx, copy_id, status)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("副本 {copy_id} 不存在")))?;
    tx.commit().await?;
    cache::invalidate_book(&state.redis, copy.book_id).await;
    Ok(updated)
}

fn map_copy_error(err: sqlx::Error, book_id: Uuid) -> AppError {
    if let sqlx::Error::Database(db_err) = &err {
        if db_err.code().as_deref() == Some("23505") {
            return AppError::conflict("BARCODE_TAKEN", "条码已存在");
        }
        if db_err.code().as_deref() == Some("23503") {
            return AppError::NotFound(format!("图书 {book_id} 不存在"));
        }
    }
    AppError::Database(err)
}
