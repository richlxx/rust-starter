//! 用户业务规则：注册、凭据校验、令牌签发 / 刷新 / 注销。

use std::sync::OnceLock;

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use sqlx::PgPool;
use uuid::Uuid;
use validator::Validate;

use crate::auth::{jwt, refresh};
use crate::error::AppError;
use crate::state::AppState;

use super::dto::{LoginRequest, RefreshRequest, RegisterRequest, TokenResponse};
use super::model::User;
use super::repo::{self, NewUser};

pub async fn register(pool: &PgPool, payload: RegisterRequest) -> Result<User, AppError> {
    payload.validate()?;

    let username = payload.username.trim().to_lowercase();
    let email = payload.email.trim().to_lowercase();
    if !username
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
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
    repo::insert(pool, new_user)
        .await
        .map_err(map_register_error)
}

/// 校验用户名/邮箱 + 密码。失败统一返回 `INVALID_CREDENTIALS`，不区分“用户不存在”与“密码错误”。
pub async fn authenticate(pool: &PgPool, payload: LoginRequest) -> Result<User, AppError> {
    payload.validate()?;
    let identifier = payload.identifier.trim().to_lowercase();

    let Some(user) = repo::find_by_username_or_email(pool, &identifier).await? else {
        // 用户不存在时也执行一次 Argon2 校验，使响应耗时与“密码错误”路径接近，防止计时侧信道枚举用户名
        verify_password(payload.password, dummy_password_hash().to_owned()).await?;
        return Err(invalid_credentials());
    };

    if user.status != "active" {
        return Err(AppError::forbidden("USER_DISABLED", "账号已被禁用"));
    }
    if !verify_password(payload.password, user.password_hash.clone()).await? {
        return Err(invalid_credentials());
    }
    Ok(user)
}

/// 登录：校验凭据后签发访问令牌（JWT）与刷新令牌（Redis）。
pub async fn login(state: &AppState, payload: LoginRequest) -> Result<TokenResponse, AppError> {
    let user = authenticate(&state.db, payload).await?;
    issue_tokens(state, &user).await
}

/// 刷新：兑换一次性刷新令牌（旧令牌立即失效），并旋转出新的一对令牌。
pub async fn refresh_tokens(
    state: &AppState,
    payload: RefreshRequest,
) -> Result<TokenResponse, AppError> {
    payload.validate()?;
    let Some(user_id) = refresh::consume(&state.redis, &payload.refresh_token).await? else {
        return Err(AppError::unauthorized(
            "INVALID_REFRESH_TOKEN",
            "刷新令牌无效或已过期",
        ));
    };
    let user = repo::find_by_id(&state.db, user_id)
        .await?
        .filter(|user| user.status == "active")
        .ok_or_else(|| AppError::unauthorized("INVALID_REFRESH_TOKEN", "账号不可用"))?;
    issue_tokens(state, &user).await
}

/// 登出：撤销刷新令牌（幂等）。
pub async fn logout(state: &AppState, payload: RefreshRequest) -> Result<(), AppError> {
    payload.validate()?;
    refresh::revoke(&state.redis, &payload.refresh_token).await
}

pub async fn get_user(pool: &PgPool, id: Uuid) -> Result<User, AppError> {
    repo::find_by_id(pool, id)
        .await?
        .ok_or_else(|| AppError::NotFound("用户不存在".to_owned()))
}

async fn issue_tokens(state: &AppState, user: &User) -> Result<TokenResponse, AppError> {
    let auth = &state.config.auth;
    let access_token = jwt::encode_access_token(auth, user.id, &user.role)?;
    let refresh_token = refresh::generate_refresh_token();
    let ttl_secs = (auth.refresh_token_ttl_days * 24 * 60 * 60) as u64;
    refresh::store(&state.redis, &refresh_token, user.id, ttl_secs).await?;
    Ok(TokenResponse {
        access_token,
        refresh_token,
        token_type: "Bearer",
        expires_in: auth.access_token_ttl_minutes * 60,
        user: user.clone().into(),
    })
}

fn invalid_credentials() -> AppError {
    AppError::unauthorized("INVALID_CREDENTIALS", "用户名/邮箱或密码错误")
}

/// 用于计时均衡的占位 Argon2 哈希：进程内首次需要时生成一次，格式与真实用户密码哈希一致。
fn dummy_password_hash() -> &'static str {
    static DUMMY_HASH: OnceLock<String> = OnceLock::new();
    DUMMY_HASH.get_or_init(|| {
        Argon2::default()
            .hash_password(b"timing-equalization-dummy-password")
            .expect("生成占位密码哈希失败")
            .to_string()
    })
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
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    })
    .await
    .map_err(|err| AppError::Internal(anyhow::anyhow!("密码校验任务异常: {err}")))
}

/// 捕获唯一约束冲突（SQLSTATE 23505），翻译成对用户有意义的业务错误。
fn map_register_error(err: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db_err) = &err
        && db_err.code().as_deref() == Some("23505")
    {
        return match db_err.constraint() {
            Some("users_username_key") => AppError::conflict("USERNAME_TAKEN", "用户名已被占用"),
            Some("users_email_key") => AppError::conflict("EMAIL_TAKEN", "邮箱已被注册"),
            _ => AppError::Database(err),
        };
    }
    AppError::Database(err)
}
