//! 用户数据访问：只负责 SQL，不含业务判断。

use sqlx::PgPool;
use uuid::Uuid;

use super::model::User;

pub struct NewUser<'a> {
    pub id: Uuid,
    pub username: &'a str,
    pub email: &'a str,
    pub password_hash: &'a str,
    pub role: &'a str,
}

/// 插入新用户并返回完整行；唯一约束冲突由调用方处理。
pub async fn insert(pool: &PgPool, new_user: NewUser<'_>) -> Result<User, sqlx::Error> {
    sqlx::query_as::<_, User>(
        "INSERT INTO users (id, username, email, password_hash, role) \
         VALUES ($1, $2, $3, $4, $5) \
         RETURNING *",
    )
    .bind(new_user.id)
    .bind(new_user.username)
    .bind(new_user.email)
    .bind(new_user.password_hash)
    .bind(new_user.role)
    .fetch_one(pool)
    .await
}

/// 按用户名或邮箱查找（调用方传入已规范化为小写的标识）。
pub async fn find_by_username_or_email(
    pool: &PgPool,
    identifier: &str,
) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as::<_, User>("SELECT * FROM users WHERE username = $1 OR email = $1 LIMIT 1")
        .bind(identifier)
        .fetch_optional(pool)
        .await
}

pub async fn find_by_id(pool: &PgPool, id: Uuid) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}
