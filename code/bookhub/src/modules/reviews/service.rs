//! 评价业务：创建 / 修改 / 删除都在事务内同步维护图书评分聚合，避免先读后写漂移。

use uuid::Uuid;
use validator::Validate;

use crate::auth::extract::AuthUser;
use crate::cache;
use crate::error::AppError;
use crate::pagination::PageResponse;
use crate::state::AppState;

use super::dto::{CreateReviewRequest, ReviewListQuery, ReviewResponse, UpdateReviewRequest};
use super::repo;

pub async fn list_by_book(
    state: &AppState,
    book_id: Uuid,
    query: &ReviewListQuery,
) -> Result<PageResponse<ReviewResponse>, AppError> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM books WHERE id = $1)")
        .bind(book_id)
        .fetch_one(&state.db)
        .await?;
    if !exists {
        return Err(AppError::NotFound(format!("图书 {book_id} 不存在")));
    }
    let pagination = query.pagination();
    let (page, page_size) = pagination.normalized();
    let data = repo::list_by_book(&state.db, book_id, page, page_size).await?;
    Ok(PageResponse {
        items: data.items.into_iter().map(Into::into).collect(),
        total: data.total,
        page: data.page,
        page_size: data.page_size,
    })
}

pub async fn create(
    state: &AppState,
    auth: &AuthUser,
    book_id: Uuid,
    payload: CreateReviewRequest,
) -> Result<ReviewResponse, AppError> {
    payload.validate()?;
    let content = payload.content.trim().to_owned();

    let mut tx = state.db.begin().await?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM books WHERE id = $1)")
        .bind(book_id)
        .fetch_one(&mut *tx)
        .await?;
    if !exists {
        return Err(AppError::NotFound(format!("图书 {book_id} 不存在")));
    }

    let review_id = Uuid::now_v7();
    if let Err(err) = repo::insert(
        &mut tx,
        review_id,
        book_id,
        auth.id,
        payload.rating,
        &content,
    )
    .await
    {
        return Err(map_review_error(err));
    }
    repo::adjust_book_rating(&mut tx, book_id, i32::from(payload.rating), 1).await?;
    tx.commit().await?;
    // 评分均值/数量变化，删除图书详情缓存
    cache::invalidate_book(&state.redis, book_id).await;

    let record = repo::find_view(&state.db, review_id)
        .await?
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("评价 {review_id} 创建后未找到")))?;
    Ok(record.into())
}

pub async fn update(
    state: &AppState,
    auth: &AuthUser,
    review_id: Uuid,
    payload: UpdateReviewRequest,
) -> Result<ReviewResponse, AppError> {
    payload.validate()?;

    let mut tx = state.db.begin().await?;
    let Some(review) = repo::find_for_update(&mut tx, review_id).await? else {
        return Err(AppError::NotFound(format!("评价 {review_id} 不存在")));
    };
    if review.user_id != auth.id && auth.role != "admin" {
        return Err(AppError::forbidden("FORBIDDEN", "只能修改自己的评价"));
    }

    let new_rating = payload.rating.unwrap_or(review.rating);
    let new_content = match payload.content {
        Some(content) => content.trim().to_owned(),
        None => review.content.clone(),
    };
    repo::update(&mut tx, review_id, new_rating, &new_content).await?;
    let delta = i32::from(new_rating) - i32::from(review.rating);
    if delta != 0 {
        repo::adjust_book_rating(&mut tx, review.book_id, delta, 0).await?;
    }
    let book_id = review.book_id;
    tx.commit().await?;
    cache::invalidate_book(&state.redis, book_id).await;

    let record = repo::find_view(&state.db, review_id)
        .await?
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("评价 {review_id} 更新后未找到")))?;
    Ok(record.into())
}

pub async fn delete(state: &AppState, auth: &AuthUser, review_id: Uuid) -> Result<(), AppError> {
    let mut tx = state.db.begin().await?;
    let Some(review) = repo::find_for_update(&mut tx, review_id).await? else {
        return Err(AppError::NotFound(format!("评价 {review_id} 不存在")));
    };
    if review.user_id != auth.id && auth.role != "admin" {
        return Err(AppError::forbidden("FORBIDDEN", "只能删除自己的评价"));
    }
    repo::delete(&mut tx, review_id).await?;
    repo::adjust_book_rating(&mut tx, review.book_id, -i32::from(review.rating), -1).await?;
    let book_id = review.book_id;
    tx.commit().await?;
    cache::invalidate_book(&state.redis, book_id).await;
    Ok(())
}

fn map_review_error(err: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db_err) = &err {
        if db_err.code().as_deref() == Some("23505") {
            return AppError::conflict("ALREADY_REVIEWED", "你已经评价过这本书，可以修改已有评价");
        }
        if db_err.code().as_deref() == Some("23503") {
            return AppError::NotFound("关联的图书或用户不存在".to_owned());
        }
    }
    AppError::Database(err)
}
