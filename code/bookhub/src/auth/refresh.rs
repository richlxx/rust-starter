//! 刷新令牌：不透明随机串，存储在 Redis 中，支持轮换（一次性使用）与注销。

use redis::AsyncCommands;
use redis::aio::ConnectionManager;
use uuid::Uuid;

use crate::error::AppError;

const KEY_PREFIX: &str = "auth:refresh:";

/// 生成 64 位十六进制的不透明刷新令牌。
/// 两个 UUID v4 拼接，各含 122 位随机性，不携带任何用户信息。
pub fn generate_refresh_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn key(token: &str) -> String {
    format!("{KEY_PREFIX}{token}")
}

fn redis_error(context: &'static str) -> impl FnOnce(redis::RedisError) -> AppError {
    move |err| AppError::Internal(anyhow::anyhow!("{context}: {err}"))
}

/// 存储刷新令牌 → 用户 ID，带 TTL（秒）。
pub async fn store(
    redis: &ConnectionManager,
    token: &str,
    user_id: Uuid,
    ttl_secs: u64,
) -> Result<(), AppError> {
    let mut conn = redis.clone();
    let _: () = conn
        .set_ex(key(token), user_id.to_string(), ttl_secs)
        .await
        .map_err(redis_error("写入刷新令牌失败"))?;
    Ok(())
}

/// 原子地取出并删除刷新令牌（Redis `GETDEL`）：保证同一令牌只能被兑换一次。
/// 返回 `None` 表示令牌不存在、已过期或已被使用。
pub async fn consume(redis: &ConnectionManager, token: &str) -> Result<Option<Uuid>, AppError> {
    let mut conn = redis.clone();
    let value: Option<String> = redis::cmd("GETDEL")
        .arg(key(token))
        .query_async(&mut conn)
        .await
        .map_err(redis_error("读取刷新令牌失败"))?;
    Ok(value.and_then(|raw| raw.parse::<Uuid>().ok()))
}

/// 撤销刷新令牌（登出）；令牌不存在也视为成功（幂等）。
pub async fn revoke(redis: &ConnectionManager, token: &str) -> Result<(), AppError> {
    let mut conn = redis.clone();
    let _: () = conn
        .del(key(token))
        .await
        .map_err(redis_error("删除刷新令牌失败"))?;
    Ok(())
}
