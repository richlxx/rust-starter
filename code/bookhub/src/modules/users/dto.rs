//! 请求 / 响应 DTO：校验规则写在请求结构上，响应绝不包含密码哈希。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use super::model::User;

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct RegisterRequest {
    #[validate(length(min = 3, max = 32, message = "用户名长度需在 3~32 之间"))]
    pub username: String,

    #[validate(email(message = "邮箱格式不正确"))]
    #[validate(length(max = 255, message = "邮箱过长"))]
    pub email: String,

    #[validate(length(min = 8, max = 72, message = "密码长度需在 8~72 之间"))]
    pub password: String,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct LoginRequest {
    #[validate(length(min = 1, message = "请输入用户名或邮箱"))]
    pub identifier: String,

    #[validate(length(min = 1, message = "请输入密码"))]
    pub password: String,
}

/// 对外暴露的用户信息：显式字段列表，永远不要直接序列化 `User`。
#[derive(Debug, Serialize, ToSchema)]
pub struct UserResponse {
    pub id: Uuid,
    pub username: String,
    pub email: String,
    pub role: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

impl From<User> for UserResponse {
    fn from(user: User) -> Self {
        Self {
            id: user.id,
            username: user.username,
            email: user.email,
            role: user.role,
            status: user.status,
            created_at: user.created_at,
        }
    }
}

/// 登录 / 刷新令牌的响应：双令牌 + 当前用户信息。
#[derive(Debug, Serialize, ToSchema)]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: &'static str,
    /// access token 剩余有效秒数
    pub expires_in: i64,
    pub user: UserResponse,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct RefreshRequest {
    #[validate(length(min = 1, message = "缺少 refresh_token"))]
    pub refresh_token: String,
}
