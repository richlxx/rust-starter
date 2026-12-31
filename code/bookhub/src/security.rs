//! 浏览器侧安全响应头中间件（纵深防御的一部分）。
//!
//! API 响应统一附加：
//! - `X-Content-Type-Options: nosniff`：禁止浏览器 MIME 嗅探（尤其保护 `/uploads` 静态文件）；
//! - `X-Frame-Options: DENY` 与 CSP `frame-ancestors 'none'`：禁止被第三方页面 iframe 嵌套（防点击劫持）；
//! - `Referrer-Policy: no-referrer`：不向第三方泄露来源 URL；
//! - `Permissions-Policy`：禁用相机、麦克风、定位等不需要的浏览器能力；
//! - 生产环境附加 `Strict-Transport-Security`（HTTPS 强制跳转）。
//!
//! Swagger UI 页面需要内联脚本与样式，因此 `/swagger-ui` 与 `/api-docs` 使用放宽的 CSP。

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderName, HeaderValue, Request, Response};
use axum::middleware::Next;

use crate::state::AppState;

const CSP_API: &str = "default-src 'none'; frame-ancestors 'none'; base-uri 'none'";
const CSP_DOCS: &str = "default-src 'self' 'unsafe-inline' data:; frame-ancestors 'none'";
const PERMISSIONS_POLICY: &str = "camera=(), microphone=(), geolocation=()";
const HSTS: &str = "max-age=31536000; includeSubDomains";

pub async fn headers_middleware(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response<Body> {
    let is_docs = {
        let path = request.uri().path();
        path.starts_with("/swagger-ui") || path.starts_with("/api-docs")
    };

    let mut response = next.run(request).await;
    let headers = response.headers_mut();

    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    headers.insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static(PERMISSIONS_POLICY),
    );
    headers.insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(if is_docs { CSP_DOCS } else { CSP_API }),
    );
    if state.config.is_production() {
        headers.insert(
            HeaderName::from_static("strict-transport-security"),
            HeaderValue::from_static(HSTS),
        );
    }

    response
}
