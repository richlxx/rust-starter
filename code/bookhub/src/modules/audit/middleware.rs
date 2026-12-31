//! 审计中间件：对所有成功的 API 写请求（POST / PUT / PATCH / DELETE 且 2xx）落一条审计日志。
//!
//! 记录内容：操作者（从 JWT 解析并补查用户名）、动作（`方法 资源类型`）、资源类型与 id、
//! 以及 `detail`（方法、完整路径、状态码、request_id）。不记录请求体，避免密码等敏感信息入库。

use axum::extract::{OriginalUri, Request, State};
use axum::http::Method;
use axum::http::header::AUTHORIZATION;
use axum::middleware::Next;
use axum::response::Response;
use serde_json::json;
use uuid::Uuid;

use crate::auth::jwt;
use crate::state::AppState;

use super::model::NewAuditLog;
use super::service;

pub async fn audit_middleware(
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

    // 嵌套路由内部拿到的 URI 可能已剥离 /api/v1 前缀，优先用 OriginalUri 还原完整路径
    let full_path = request
        .extensions()
        .get::<OriginalUri>()
        .map(|uri| uri.0.path().to_owned())
        .unwrap_or_else(|| request.uri().path().to_owned());
    let auth_header = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let request_id = request
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);

    let response = next.run(request).await;
    let status = response.status();
    // 只审计成功的写操作：4xx/5xx 说明业务未生效，不产生审计记录
    if !status.is_success() {
        return response;
    }

    let (actor_id, actor_name) = resolve_actor(&state, auth_header.as_deref()).await;
    let (resource_type, resource_id) = parse_resource(&full_path);
    let action = format!("{} {}", method.as_str(), resource_type);
    let detail = json!({
        "method": method.as_str(),
        "path": full_path,
        "status": status.as_u16(),
        "request_id": request_id,
    });
    let entry = NewAuditLog {
        actor_id,
        actor_name,
        action,
        resource_type,
        resource_id,
        detail,
    };
    if let Err(err) = service::record(&state, entry).await {
        tracing::warn!(error = ?err, "写入审计日志失败");
    }
    response
}

async fn resolve_actor(state: &AppState, auth_header: Option<&str>) -> (Option<Uuid>, String) {
    let Some(token) = auth_header.and_then(|value| value.strip_prefix("Bearer ")) else {
        return (None, "anonymous".to_owned());
    };
    let Ok(claims) = jwt::decode_access_token(&state.config.auth, token) else {
        return (None, "anonymous".to_owned());
    };
    let username: Option<String> = sqlx::query_scalar("SELECT username FROM users WHERE id = $1")
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await
        .unwrap_or(None);
    (
        Some(claims.sub),
        username.unwrap_or_else(|| "unknown".to_owned()),
    )
}

/// 从完整路径提取资源类型与资源 id：
/// `/api/v1/books/{uuid}/cover` → `("books", Some(uuid))`；`/api/v1/authors` → `("authors", None)`。
pub fn parse_resource(path: &str) -> (String, Option<String>) {
    let rest = path
        .strip_prefix("/api/v1/")
        .unwrap_or_else(|| path.trim_start_matches('/'));
    let mut segments = rest.split('/').filter(|segment| !segment.is_empty());
    let resource_type = segments.next().unwrap_or("unknown").to_owned();
    let resource_id = segments
        .next()
        .and_then(|segment| Uuid::parse_str(segment).ok())
        .map(|id| id.to_string());
    (resource_type, resource_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_resource_extracts_type_and_uuid() {
        let id = "0190f3c0-0000-7000-8000-000000000001";
        assert_eq!(
            parse_resource(&format!("/api/v1/books/{id}/cover")),
            ("books".to_owned(), Some(id.to_owned()))
        );
        assert_eq!(
            parse_resource("/api/v1/authors"),
            ("authors".to_owned(), None)
        );
        assert_eq!(
            parse_resource("/api/v1/auth/register"),
            ("auth".to_owned(), None)
        );
        assert_eq!(
            parse_resource("/api/v1/copies/not-a-uuid/status"),
            ("copies".to_owned(), None)
        );
    }
}
