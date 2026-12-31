//! `Idempotency-Key` 幂等中间件：让客户端可以安全地重试写请求。
//!
//! 工作方式（以「借书」为例，任何 POST/PUT/PATCH/DELETE 只要带 `Idempotency-Key` 头都适用）：
//! 1. 同一个身份（JWT `sub` 或 IP）+ 方法 + 路径 + key 组成 Redis 记录；
//! 2. 首次请求用 `SET NX PX` 写入 `Processing` 占位（30 秒），然后执行下游；
//! 3. 下游成功（2xx）→ 把状态码与响应体保存为 `Completed`（24 小时），重试时原样重放并带
//!    `Idempotent-Replayed: true`；下游失败（非 2xx）→ 删除占位，允许用同一个 key 重试；
//! 4. 同一个 key 但请求体指纹不同 → 409 `IDEMPOTENCY_KEY_REUSED`；占位尚未完成 → 409
//!    `IDEMPOTENCY_IN_PROGRESS`（带 `Retry-After`）。

use axum::body::Body;
use axum::extract::{OriginalUri, Request, State};
use axum::http::header::{CONTENT_TYPE, HeaderName, HeaderValue, RETRY_AFTER};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::auth::jwt;
use crate::cache;
use crate::error::AppError;
use crate::rate_limit::{bearer_token, client_ip};
use crate::state::AppState;

pub const IDEMPOTENCY_HEADER: &str = "idempotency-key";
pub const REPLAYED_HEADER: &str = "idempotent-replayed";

/// 占位锁的 TTL：持有者崩溃后最多 30 秒自动释放
const PROCESSING_TTL_MS: u64 = 30_000;
/// 成功响应快照的保留时间：24 小时
const COMPLETED_TTL_SECS: u64 = 86_400;
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
struct IdempotencyRecord {
    fingerprint: String,
    state: IdempotencyState,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum IdempotencyState {
    Processing,
    Completed {
        status: u16,
        content_type: Option<String>,
        body: String,
    },
}

/// 请求体指纹：FNV-1a 64 位哈希（非加密用途，仅用于判断“同一个 key 的请求体是否一致”）。
pub fn payload_fingerprint(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn is_valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn idempotency_key(identity: &str, method: &str, path: &str, key: &str) -> String {
    format!("bookhub:idempotency:{identity}:{method}:{path}:{key}")
}

fn conflict_in_progress() -> Response {
    let mut response = AppError::conflict(
        "IDEMPOTENCY_IN_PROGRESS",
        "相同 Idempotency-Key 的请求正在处理中，请稍后重试",
    )
    .into_response();
    response
        .headers_mut()
        .insert(RETRY_AFTER, HeaderValue::from_static("1"));
    response
}

/// 对已存在的幂等记录求值：返回重放响应，或构造 409 冲突响应。
fn evaluate_existing(record: IdempotencyRecord, fingerprint: &str) -> Response {
    if record.fingerprint != fingerprint {
        return AppError::conflict(
            "IDEMPOTENCY_KEY_REUSED",
            "相同 Idempotency-Key 被用于不同的请求内容",
        )
        .into_response();
    }
    match record.state {
        IdempotencyState::Processing => conflict_in_progress(),
        IdempotencyState::Completed {
            status,
            content_type,
            body,
        } => {
            let status = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            let mut response = Response::builder()
                .status(status)
                .body(Body::from(body))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            if let Some(content_type) = content_type
                && let Ok(value) = HeaderValue::from_str(&content_type)
            {
                response.headers_mut().insert(CONTENT_TYPE, value);
            }
            response.headers_mut().insert(
                HeaderName::from_static(REPLAYED_HEADER),
                HeaderValue::from_static("true"),
            );
            response
        }
    }
}

pub async fn idempotency_middleware(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let method = request.method().clone();
    if !matches!(
        method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        return next.run(request).await;
    }
    let Some(raw_key) = request.headers().get(IDEMPOTENCY_HEADER) else {
        return next.run(request).await;
    };
    let key = match raw_key.to_str() {
        Ok(value) => value.trim().to_owned(),
        Err(_) => {
            return AppError::bad_request(
                "INVALID_IDEMPOTENCY_KEY",
                "Idempotency-Key 只能包含 ASCII 字符",
            )
            .into_response();
        }
    };
    if !is_valid_key(&key) {
        return AppError::bad_request(
            "INVALID_IDEMPOTENCY_KEY",
            "Idempotency-Key 需为 1~64 位字母、数字、连字符或下划线",
        )
        .into_response();
    }

    let full_path = request
        .extensions()
        .get::<OriginalUri>()
        .map(|uri| uri.0.path().to_owned())
        .unwrap_or_else(|| request.uri().path().to_owned());
    let identity = match bearer_token(request.headers())
        .and_then(|token| jwt::decode_access_token(&state.config.auth, token).ok())
    {
        Some(claims) => format!("user:{}", claims.sub),
        None => format!("ip:{}", client_ip(request.headers())),
    };
    let redis_key = idempotency_key(&identity, method.as_str(), &full_path, &key);

    let (parts, body) = request.into_parts();
    let bytes = match axum::body::to_bytes(body, MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return AppError::bad_request("INVALID_BODY", "读取请求体失败或请求体过大")
                .into_response();
        }
    };
    let fingerprint = payload_fingerprint(&bytes);
    let request = Request::from_parts(parts, Body::from(bytes));

    // 1. 已有记录（已完成或处理中）
    match cache::get(&state.redis, &redis_key).await {
        Ok(Some(raw)) => {
            if let Ok(record) = serde_json::from_str::<IdempotencyRecord>(&raw) {
                return evaluate_existing(record, &fingerprint);
            }
            // 损坏的记录：删掉后按新请求处理
            let _ = cache::del(&state.redis, &redis_key).await;
        }
        Ok(None) => {}
        Err(err) => {
            // Redis 故障：幂等保证降级，直接处理请求（不能因 Redis 抖动拒绝写请求）
            tracing::warn!(error = ?err, "读取幂等记录失败，本次请求降级直接处理");
            return next.run(request).await;
        }
    }

    // 2. 用 SET NX PX 原子占位，防止同一 key 的并发请求同时执行
    let processing = IdempotencyRecord {
        fingerprint: fingerprint.clone(),
        state: IdempotencyState::Processing,
    };
    let processing_raw = serde_json::to_string(&processing).unwrap_or_default();
    let acquired = match cache::set_nx_px(
        &state.redis,
        &redis_key,
        &processing_raw,
        PROCESSING_TTL_MS,
    )
    .await
    {
        Ok(acquired) => acquired,
        Err(err) => {
            // 占位命令也失败：说明 Redis 当前不可用，同样降级直接处理
            tracing::warn!(error = ?err, "写入幂等占位失败，本次请求降级直接处理");
            return next.run(request).await;
        }
    };
    if !acquired {
        // 竞争失败：再读一次，可能是刚完成的响应快照
        match cache::get(&state.redis, &redis_key).await {
            Ok(Some(raw)) => {
                if let Ok(record) = serde_json::from_str::<IdempotencyRecord>(&raw) {
                    return evaluate_existing(record, &fingerprint);
                }
                return conflict_in_progress();
            }
            Ok(None) => return conflict_in_progress(),
            Err(err) => {
                tracing::warn!(error = ?err, "重读幂等记录失败，本次请求降级直接处理");
                return next.run(request).await;
            }
        }
    }

    // 3. 执行下游
    let response = next.run(request).await;
    let status = response.status();
    if !status.is_success() {
        // 失败（4xx/5xx）：释放占位，客户端修正后可用同一个 key 重试
        if let Err(err) = cache::del(&state.redis, &redis_key).await {
            tracing::warn!(error = ?err, "释放幂等占位失败，将在锁过期后自动释放");
        }
        return response;
    }

    // 成功：保存响应快照（24 小时），之后相同 key + 相同请求体直接重放
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let (parts, body) = response.into_parts();
    let body_bytes = axum::body::to_bytes(body, MAX_BODY_BYTES)
        .await
        .unwrap_or_default();
    let record = IdempotencyRecord {
        fingerprint,
        state: IdempotencyState::Completed {
            status: status.as_u16(),
            content_type,
            body: String::from_utf8_lossy(&body_bytes).into_owned(),
        },
    };
    match serde_json::to_string(&record) {
        Ok(raw) => {
            if let Err(err) =
                cache::set_ex(&state.redis, &redis_key, &raw, COMPLETED_TTL_SECS).await
            {
                tracing::warn!(
                    error = ?err,
                    "保存幂等响应快照失败，重试可能重复执行（占位锁 30 秒后过期）"
                );
            }
        }
        Err(err) => tracing::warn!(error = ?err, "序列化幂等响应快照失败"),
    }
    Response::from_parts(parts, Body::from(body_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_is_stable_and_sensitive_to_content() {
        let empty = payload_fingerprint(b"");
        assert_eq!(empty, "cbf29ce484222325");
        assert_eq!(payload_fingerprint(b"hello"), payload_fingerprint(b"hello"));
        assert_ne!(payload_fingerprint(b"hello"), payload_fingerprint(b"hellp"));
        assert_eq!(payload_fingerprint(b"hello").len(), 16);
    }

    #[test]
    fn key_validation() {
        assert!(is_valid_key("borrow-key_1"));
        assert!(!is_valid_key(""));
        assert!(!is_valid_key("has space"));
        assert!(!is_valid_key("中文"));
        assert!(!is_valid_key(&"a".repeat(65)));
        assert!(is_valid_key(&"a".repeat(64)));
    }

    #[test]
    fn key_includes_identity_method_path_and_key() {
        assert_eq!(
            idempotency_key("user:abc", "POST", "/api/v1/loans", "k1"),
            "bookhub:idempotency:user:abc:POST:/api/v1/loans:k1"
        );
    }
}
