//! JWT 访问令牌：HS256 签发与校验。
//!
//! 访问令牌设计为短生命周期（默认 15 分钟）、无状态：服务端只校验签名与过期时间，
//! 不查数据库。需要撤销时通过刷新令牌（Redis）与短过期时间共同约束。

use chrono::{Duration, Utc};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::config::AuthSection;
use crate::error::AppError;

const TOKEN_TYPE: &str = "access";

#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    /// 用户 ID
    pub sub: Uuid,
    /// 角色（member / admin）
    pub role: String,
    /// 令牌类型，防止 refresh token 等其它令牌被当作 access token 使用
    pub typ: String,
    pub iat: i64,
    pub exp: i64,
}

pub fn encode_access_token(
    auth: &AuthSection,
    user_id: Uuid,
    role: &str,
) -> Result<String, AppError> {
    let now = Utc::now();
    let claims = Claims {
        sub: user_id,
        role: role.to_owned(),
        typ: TOKEN_TYPE.to_owned(),
        iat: now.timestamp(),
        exp: (now + Duration::minutes(auth.access_token_ttl_minutes)).timestamp(),
    };
    let encoding_key = EncodingKey::from_secret(auth.jwt_secret.as_bytes())
        .map_err(|err| AppError::Internal(anyhow::anyhow!("JWT 签名密钥无效: {err}")))?;
    encode(&Header::default(), &claims, &encoding_key)
        .map_err(|err| AppError::Internal(anyhow::anyhow!("签发访问令牌失败: {err}")))
}

pub fn decode_access_token(auth: &AuthSection, token: &str) -> Result<Claims, AppError> {
    let validation = Validation {
        algorithms: vec![Algorithm::HS256],
        ..Validation::default() // 校验 exp
    };
    let decoding_key = DecodingKey::from_secret(auth.jwt_secret.as_bytes())
        .map_err(|err| AppError::Internal(anyhow::anyhow!("JWT 校验密钥无效: {err}")))?;
    let data = decode::<Claims>(token, &decoding_key, &validation)
        .map_err(|_| AppError::unauthorized("INVALID_TOKEN", "访问令牌无效或已过期"))?;
    if data.claims.typ != TOKEN_TYPE {
        return Err(AppError::unauthorized("INVALID_TOKEN", "令牌类型不正确"));
    }
    Ok(data.claims)
}
