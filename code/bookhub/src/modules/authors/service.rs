use sqlx::PgPool;
use uuid::Uuid;
use validator::Validate;

use crate::error::AppError;

use super::dto::{CreateAuthorRequest, UpdateAuthorRequest};
use super::model::Author;
use super::repo;

pub async fn list(pool: &PgPool, keyword: Option<&str>) -> Result<Vec<Author>, AppError> {
    repo::list(pool, keyword).await.map_err(AppError::Database)
}

pub async fn get(pool: &PgPool, id: Uuid) -> Result<Author, AppError> {
    repo::find_by_id(pool, id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("作者 {id} 不存在")))
}

pub async fn create(pool: &PgPool, payload: CreateAuthorRequest) -> Result<Author, AppError> {
    payload.validate()?;
    let name = payload.name.trim();
    let bio = payload.bio.unwrap_or_default();
    repo::insert(pool, Uuid::now_v7(), name, bio.trim())
        .await
        .map_err(AppError::Database)
}

pub async fn update(
    pool: &PgPool,
    id: Uuid,
    payload: UpdateAuthorRequest,
) -> Result<Author, AppError> {
    payload.validate()?;
    let name = payload.name.as_deref().map(str::trim);
    let bio = payload.bio.as_deref().map(str::trim);
    repo::update(pool, id, name, bio)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("作者 {id} 不存在")))
}

pub async fn delete(pool: &PgPool, id: Uuid) -> Result<(), AppError> {
    match repo::delete(pool, id).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(AppError::NotFound(format!("作者 {id} 不存在"))),
        Err(sqlx::Error::Database(db_err)) if db_err.code().as_deref() == Some("23503") => Err(
            AppError::conflict("AUTHOR_IN_USE", "该作者仍有图书，无法删除"),
        ),
        Err(err) => Err(AppError::Database(err)),
    }
}
