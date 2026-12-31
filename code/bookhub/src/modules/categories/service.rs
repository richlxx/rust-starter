use sqlx::PgPool;
use uuid::Uuid;
use validator::Validate;

use crate::error::AppError;

use super::dto::{CreateCategoryRequest, UpdateCategoryRequest};
use super::model::Category;
use super::repo;

pub async fn list(pool: &PgPool) -> Result<Vec<Category>, AppError> {
    repo::list(pool).await.map_err(AppError::Database)
}

pub async fn get(pool: &PgPool, id: Uuid) -> Result<Category, AppError> {
    repo::find_by_id(pool, id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("分类 {id} 不存在")))
}

pub async fn create(pool: &PgPool, payload: CreateCategoryRequest) -> Result<Category, AppError> {
    payload.validate()?;
    repo::insert(pool, Uuid::now_v7(), payload.name.trim())
        .await
        .map_err(map_category_error)
}

pub async fn update(
    pool: &PgPool,
    id: Uuid,
    payload: UpdateCategoryRequest,
) -> Result<Category, AppError> {
    payload.validate()?;
    repo::update(pool, id, payload.name.trim())
        .await
        .map_err(map_category_error)?
        .ok_or_else(|| AppError::NotFound(format!("分类 {id} 不存在")))
}

pub async fn delete(pool: &PgPool, id: Uuid) -> Result<(), AppError> {
    if repo::delete(pool, id).await? {
        Ok(())
    } else {
        Err(AppError::NotFound(format!("分类 {id} 不存在")))
    }
}

fn map_category_error(err: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db_err) = &err {
        if db_err.code().as_deref() == Some("23505") {
            return AppError::conflict("CATEGORY_TAKEN", "分类名已存在");
        }
    }
    AppError::Database(err)
}
