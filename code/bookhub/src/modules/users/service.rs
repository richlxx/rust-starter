//! 用户业务规则：校验 → 密码哈希/校验 → 数据访问 → 错误翻译。

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use sqlx::PgPool;
use uuid::Uuid;
use validator::Validate;

use crate::error::AppError;

use super::dto::{LoginRequest, RegisterRequest};
use super::model::User;
use super::repo::{self, NewUser};

pub async fn register(pool: &PgPool, payload: RegisterRequest) -> Result<User, AppError> {
    payload.validate()?;

    let username = payload.username.trim().to_lowercase();
    let email = payload.email.trim().to_lowercase();
    if !username.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(AppError::bad_request(
            "INVALID_USERNAME",
            "用户名只能包含字母、数字和下划线",
        ));
    }

    let password_hash = hash_password(payload.password).await?;
    let new_user = NewUser {
        id: Uuid::now_v7(),
        username: &username,
        email: &email,
        password_hash: &password_hash,
        role: "member",
    };
    repo::insert(pool, new_user).await.map_err(map_register_error)
}

/// 校验用户名/邮箱 + 密码。登录失败统一返回 `INVALID_CREDENTIALS`，不区分“用户不存在”与“密码错误”。
pub async fn authenticate(pool: &PgPool, payload: LoginRequest) -> Result<User, AppError> {
    payload.validate()?;
    let identifier = payload.identifier.trim().to_lowercase();

    let user = repo::find_by_username_or_email(pool, &identifier)
        .await?
        .ok_or_else(invalid_credentials)?;

    if user.status != "active" {
        return Err(AppError::forbidden("USER_DISABLED", "账号已被禁用"));
    }
    if !verify_password(payload.password, user.password_hash.clone()).await? {
        return Err(invalid_credentials());
    }
    Ok(user)
}

fn invalid_credentials() -> AppError {
    AppError::unauthorized("INVALID_CREDENTIALS", "用户名/邮箱或密码错误")
}

/// Argon2 是 CPU/内存密集操作，必须放进 `spawn_blocking`，避免阻塞 Tokio 工作线程。
pub async fn hash_password(password: String) -> Result<String, AppError> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|hash| hash.to_string())
            .map_err(|err| anyhow::anyhow!("密码哈希失败: {err}"))
    })
    .await
    .map_err(|err| AppError::Internal(anyhow::anyhow!("密码哈希任务异常: {err}")))?
    .map_err(AppError::Internal)
}

pub async fn verify_password(password: String, password_hash: String) -> Result<bool, AppError> {
    tokio::task::spawn_blocking(move || {
        let Ok(parsed) = PasswordHash::new(&password_hash) else {
            return false;
        };
        Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok()
    })
    .await
    .map_err(|err| AppError::Internal(anyhow::anyhow!("密码校验任务异常: {err}")))
}

/// 捕获唯一约束冲突（SQLSTATE 23505），翻译成对用户有意义的业务错误。
/// 即使曾经查过重名，并发注册仍可能同时通过检查，最终仍要靠数据库唯一索引兜底。
fn map_register_error(err: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db_err) = &err {
        if db_err.code().as_deref() == Some("23505") {
            return match db_err.constraint() {
                Some("users_username_key") => {
                    AppError::conflict("USERNAME_TAKEN", "用户名已被占用")
                }
                Some("users_email_key") => AppError::conflict("EMAIL_TAKEN", "邮箱已被注册"),
                _ => AppError::Database(err),
            };
        }
    }
    AppError::Database(err)
}
