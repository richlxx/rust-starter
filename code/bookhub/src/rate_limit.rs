//! 基于 Redis ZSET + Lua 的滑动窗口限流中间件。
//!
//! 两条限流通道：
//! - `auth_rate_limit`：登录/注册/刷新等认证接口，按客户端 IP 限流，阈值更严格；
//! - `api_rate_limit`：业务接口，优先按登录用户（JWT `sub`）限流，未登录按 IP。
//!
//! 规则：`limit` 次请求 / `window_secs` 秒。Lua 脚本在 Redis 内原子完成
//! “清理过期记录 → 计数 → 写入本次请求 → 返回剩余额度或重试等待时间”。

use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use uuid::Uuid;

use crate::auth::jwt;
use crate::state::AppState;

pub const AUTH_SCOPE: &str = "auth";
pub const API_SCOPE: &str = "api";

const RATE_LIMIT_KEY_PREFIX: &str = "bookhub:ratelimit";
const HEADER_LIMIT: HeaderName = HeaderName::from_static("x-ratelimit-limit");
const HEADER_REMAINING: HeaderName = HeaderName::from_static("x-ratelimit-remaining");

/// KEYS[1] = 限流 key（ZSET）
/// ARGV[1] = 当前毫秒时间戳, ARGV[2] = 窗口毫秒数, ARGV[3] = 阈值, ARGV[4] = 本次请求的唯一成员
/// 返回 {是否放行(1/0), 建议重试等待毫秒, 剩余额度}
const SLIDING_WINDOW_SCRIPT: &str = r#"
local key = KEYS[1]
local now = tonumber(ARGV[1])
local window = tonumber(ARGV[2])
local limit = tonumber(ARGV[3])
local member = ARGV[4]

-- 移除窗口之外的旧请求记录
redis.call('ZREMRANGEBYSCORE', key, '-inf', now - window)

local count = redis.call('ZCARD', key)
if count >= limit then
    local oldest = redis.call('ZRANGE', key, 0, 0, 'WITHSCORES')
    local retry = window
    if oldest[2] then
        retry = tonumber(oldest[2]) + window - now
    end
    if retry < 1 then retry = 1 end
    return {0, math.floor(retry), 0}
end

redis.call('ZADD', key, now, member)
-- key 的存活时间不超过一个窗口，避免冷门 key 永久占用内存
redis.call('PEXPIRE', key, window)
return {1, 0, limit - count - 1}
"#;

pub async fn auth_rate_limit(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let cfg = &state.config.rate_limit;
    let identity = format!("ip:{}", client_ip(request.headers()));
    enforce(
        &state,
        AUTH_SCOPE,
        &identity,
        cfg.auth_limit,
        cfg.auth_window_secs,
        request,
        next,
    )
    .await
}

pub async fn api_rate_limit(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let cfg = &state.config.rate_limit;
    let identity = match bearer_token(request.headers())
        .and_then(|token| jwt::decode_access_token(&state.config.auth, token).ok())
    {
        Some(claims) => format!("user:{}", claims.sub),
        None => format!("ip:{}", client_ip(request.headers())),
    };
    enforce(
        &state,
        API_SCOPE,
        &identity,
        cfg.api_limit,
        cfg.api_window_secs,
        request,
        next,
    )
    .await
}

async fn enforce(
    state: &AppState,
    scope: &str,
    identity: &str,
    limit: u32,
    window_secs: u64,
    request: Request,
    next: Next,
) -> Response {
    let key = rate_limit_key(scope, identity);
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let window_ms = (window_secs.max(1) * 1000) as i64;
    let member = format!("{now_ms}-{}", Uuid::new_v4().simple());

    let mut conn = state.redis.clone();
    let result: Result<(i64, i64, i64), _> = redis::Script::new(SLIDING_WINDOW_SCRIPT)
        .key(&key)
        .arg(now_ms)
        .arg(window_ms)
        .arg(i64::from(limit))
        .arg(member)
        .invoke_async(&mut conn)
        .await;

    let (allowed, retry_after_ms, remaining) = match result {
        Ok(values) => values,
        Err(err) => {
            // 限流依赖 Redis：Redis 故障时选择“放行”而非拒绝，避免限流组件成为全站单点
            tracing::warn!(error = ?err, %scope, %identity, "限流脚本执行失败，本次请求放行");
            return next.run(request).await;
        }
    };

    let limit_header = HeaderValue::from_str(&limit.to_string()).expect("limit 数值可转为 header");
    if allowed == 0 {
        let retry_secs = (retry_after_ms.max(1) + 999) / 1000;
        let body = json!({
            "error": {
                "code": "RATE_LIMITED",
                "message": "请求过于频繁，请稍后再试",
                "details": null,
            }
        });
        let mut response = (StatusCode::TOO_MANY_REQUESTS, Json(body)).into_response();
        let headers = response.headers_mut();
        headers.insert(
            RETRY_AFTER,
            HeaderValue::from_str(&retry_secs.max(1).to_string()).expect("retry 数值可转为 header"),
        );
        headers.insert(HEADER_LIMIT, limit_header);
        headers.insert(HEADER_REMAINING, HeaderValue::from_static("0"));
        return response;
    }

    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(HEADER_LIMIT, limit_header);
    headers.insert(
        HEADER_REMAINING,
        HeaderValue::from_str(&remaining.max(0).to_string()).expect("remaining 数值可转为 header"),
    );
    response
}

pub fn rate_limit_key(scope: &str, identity: &str) -> String {
    format!("{RATE_LIMIT_KEY_PREFIX}:{scope}:{identity}")
}

/// 客户端 IP：优先取反向代理写入的 `X-Forwarded-For`（第一段），其次 `X-Real-IP`，最后回环地址。
pub(crate) fn client_ip(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|ip| !ip.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "127.0.0.1".to_owned())
}

pub(crate) fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_includes_scope_and_identity() {
        assert_eq!(
            rate_limit_key("auth", "ip:1.2.3.4"),
            "bookhub:ratelimit:auth:ip:1.2.3.4"
        );
    }

    #[test]
    fn client_ip_prefers_forwarded_header() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.9, 10.0.0.1"),
        );
        assert_eq!(client_ip(&headers), "203.0.113.9");

        let mut headers = HeaderMap::new();
        headers.insert("x-real-ip", HeaderValue::from_static("198.51.100.7"));
        assert_eq!(client_ip(&headers), "198.51.100.7");

        assert_eq!(client_ip(&HeaderMap::new()), "127.0.0.1");
    }
}
