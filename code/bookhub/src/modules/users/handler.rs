//! HTTP 入口：提取请求 → 调 service → 包装响应。

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;

use crate::auth::extract::AuthUser;
use crate::error::AppError;
use crate::state::AppState;

use super::dto::{LoginRequest, RefreshRequest, RegisterRequest, TokenResponse, UserResponse};
use super::service;

/// `POST /api/v1/auth/register`
pub async fn register(
    State(state): State<AppState>,
    Json(payload): Json<RegisterRequest>,
) -> Result<(StatusCode, Json<UserResponse>), AppError> {
    let user = service::register(&state.db, payload).await?;
    Ok((StatusCode::CREATED, Json(user.into())))
}

/// `POST /api/v1/auth/login`：校验凭据并签发 access + refresh 令牌。
pub async fn login(
    State(state): State<AppState>,
    Json(payload): Json<LoginRequest>,
) -> Result<Json<TokenResponse>, AppError> {
    let tokens = service::login(&state, payload).await?;
    Ok(Json(tokens))
}

/// `POST /api/v1/auth/refresh`：用刷新令牌换取新的一对令牌（旧刷新令牌立即失效）。
pub async fn refresh(
    State(state): State<AppState>,
    Json(payload): Json<RefreshRequest>,
) -> Result<Json<TokenResponse>, AppError> {
    let tokens = service::refresh_tokens(&state, payload).await?;
    Ok(Json(tokens))
}

/// `POST /api/v1/auth/logout`：撤销刷新令牌。
pub async fn logout(
    State(state): State<AppState>,
    Json(payload): Json<RefreshRequest>,
) -> Result<StatusCode, AppError> {
    service::logout(&state, payload).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/users/me`：当前登录用户信息（`AuthUser` 提取器负责鉴权）。
pub async fn me(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<UserResponse>, AppError> {
    let user = service::get_user(&state.db, auth.id).await?;
    Ok(Json(user.into()))
}
