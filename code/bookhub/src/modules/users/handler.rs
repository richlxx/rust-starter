//! HTTP 入口：提取请求 → 调 service → 包装响应。

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;

use crate::error::AppError;
use crate::state::AppState;

use super::dto::{LoginRequest, RegisterRequest, UserResponse};
use super::service;

/// `POST /api/v1/auth/register`
pub async fn register(
    State(state): State<AppState>,
    Json(payload): Json<RegisterRequest>,
) -> Result<(StatusCode, Json<UserResponse>), AppError> {
    let user = service::register(&state.db, payload).await?;
    Ok((StatusCode::CREATED, Json(user.into())))
}

/// `POST /api/v1/auth/login`
/// 本章只校验凭据并返回用户信息；第 14 章会替换为签发 access/refresh 令牌。
pub async fn login(
    State(state): State<AppState>,
    Json(payload): Json<LoginRequest>,
) -> Result<Json<UserResponse>, AppError> {
    let user = service::authenticate(&state.db, payload).await?;
    Ok(Json(user.into()))
}
