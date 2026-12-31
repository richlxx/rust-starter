use sqlx::PgPool;
use uuid::Uuid;

use super::model::Author;

pub async fn insert(pool: &PgPool, id: Uuid, name: &str, bio: &str) -> Result<Author, sqlx::Error> {
    sqlx::query_as::<_, Author>(
        "INSERT INTO authors (id, name, bio) VALUES ($1, $2, $3) RETURNING *",
    )
    .bind(id)
    .bind(name)
    .bind(bio)
    .fetch_one(pool)
    .await
}

pub async fn list(pool: &PgPool, keyword: Option<&str>) -> Result<Vec<Author>, sqlx::Error> {
    match keyword {
        Some(keyword) => {
            let pattern = format!("%{keyword}%");
            sqlx::query_as::<_, Author>(
                "SELECT * FROM authors WHERE name ILIKE $1 ORDER BY name LIMIT 200",
            )
            .bind(pattern)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_as::<_, Author>("SELECT * FROM authors ORDER BY name LIMIT 200")
                .fetch_all(pool)
                .await
        }
    }
}

pub async fn find_by_id(pool: &PgPool, id: Uuid) -> Result<Option<Author>, sqlx::Error> {
    sqlx::query_as::<_, Author>("SELECT * FROM authors WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn update(
    pool: &PgPool,
    id: Uuid,
    name: Option<&str>,
    bio: Option<&str>,
) -> Result<Option<Author>, sqlx::Error> {
    sqlx::query_as::<_, Author>(
        "UPDATE authors SET name = COALESCE($2, name), bio = COALESCE($3, bio) \
         WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(name)
    .bind(bio)
    .fetch_optional(pool)
    .await
}

pub async fn delete(pool: &PgPool, id: Uuid) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("DELETE FROM authors WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}
