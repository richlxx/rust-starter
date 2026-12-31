//! 应用错误类型与统一错误响应。
//!
//! 所有 handler 通过 `Result<T, AppError>` 表达失败；`AppError` 的 `IntoResponse`
//! 负责把错误映射为状态码与统一的 JSON 错误信封：
//!
//! ```json
//! { "error": { "code": "BOOK_NOT_FOUND", "message": "图书 42 不存在", "details": null } }
//! ```

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::{Value, json};
use thiserror::Error;
use utoipa::ToSchema;
use validator::ValidationErrors;

/// 统一错误响应体（用于 OpenAPI 文档与错误信封说明）。
#[derive(Debug, Serialize, ToSchema)]
pub struct ErrorResponse {
    pub error: ErrorBody,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    pub details: Option<Value>,
}

#[derive(Debug, Error)]
pub enum AppError {
    /// 请求字段校验失败（400）
    #[error("请求参数校验失败")]
    Validation(#[from] ValidationErrors),

    /// 一般业务规则拒绝（400）
    #[error("{message}")]
    BadRequest { code: &'static str, message: String },

    /// 未认证（401）
    #[error("{message}")]
    Unauthorized { code: &'static str, message: String },

    /// 已认证但权限不足（403）
    #[error("{message}")]
    Forbidden { code: &'static str, message: String },

    /// 资源不存在（404）
    #[error("{0}")]
    NotFound(String),

    /// 与现有状态冲突（409）
    #[error("{message}")]
    Conflict { code: &'static str, message: String },

    /// 数据库操作失败（500）：由 `?` 自动转换，详细错误只进日志
    #[error("数据库操作失败")]
    Database(#[from] sqlx::Error),

    /// 未预期的内部错误（500）：详细信息只进日志，不返回给客户端
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl AppError {
    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::BadRequest {
            code,
            message: message.into(),
        }
    }

    pub fn unauthorized(code: &'static str, message: impl Into<String>) -> Self {
        Self::Unauthorized {
            code,
            message: message.into(),
        }
    }

    pub fn forbidden(code: &'static str, message: impl Into<String>) -> Self {
        Self::Forbidden {
            code,
            message: message.into(),
        }
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::Conflict {
            code,
            message: message.into(),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, code, message, details) = match self {
            AppError::Validation(errors) => (
                StatusCode::BAD_REQUEST,
                "VALIDATION_ERROR",
                "请求参数校验失败".to_owned(),
                Some(validation_details(&errors)),
            ),
            AppError::BadRequest { code, message } => {
                (StatusCode::BAD_REQUEST, code, message, None)
            }
            AppError::Unauthorized { code, message } => {
                (StatusCode::UNAUTHORIZED, code, message, None)
            }
            AppError::Forbidden { code, message } => (StatusCode::FORBIDDEN, code, message, None),
            AppError::NotFound(message) => (StatusCode::NOT_FOUND, "NOT_FOUND", message, None),
            AppError::Conflict { code, message } => (StatusCode::CONFLICT, code, message, None),
            AppError::Database(err) => {
                tracing::error!(error = ?err, "database error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "INTERNAL_ERROR",
                    "服务器内部错误".to_owned(),
                    None,
                )
            }
            AppError::Internal(err) => {
                // 完整错误链只写日志；响应里只有笼统提示，避免泄露 SQL、路径等内部信息
                tracing::error!(error = ?err, "internal server error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "INTERNAL_ERROR",
                    "服务器内部错误".to_owned(),
                    None,
                )
            }
        };

        let body = json!({
            "error": {
                "code": code,
                "message": message,
                "details": details,
            }
        });
        (status, Json(body)).into_response()
    }
}

/// 把 validator 的字段错误整理成 `{ "field": ["message", ...] }`。
fn validation_details(errors: &ValidationErrors) -> Value {
    let mut map = serde_json::Map::new();
    for (field, field_errors) in errors.field_errors() {
        let messages: Vec<String> = field_errors
            .iter()
            .map(|e| {
                e.message
                    .as_ref()
                    .map(|m| m.to_string())
                    .unwrap_or_else(|| e.code.to_string())
            })
            .collect();
        map.insert(field.to_string(), json!(messages));
    }
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use validator::Validate;

    #[derive(Validate)]
    struct Probe {
        #[validate(length(min = 3, message = "长度至少为 3"))]
        name: String,
    }

    async fn body_json(response: Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn validation_error_returns_400_with_field_details() {
        let errors = Probe { name: "ab".into() }.validate().unwrap_err();
        let response = AppError::Validation(errors).into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let json = body_json(response).await;
        assert_eq!(json["error"]["code"], "VALIDATION_ERROR");
        assert_eq!(json["error"]["details"]["name"][0], "长度至少为 3");
    }

    #[tokio::test]
    async fn internal_error_hides_details() {
        let err = AppError::Internal(anyhow::anyhow!("connection refused: postgres://secret"));
        let response = err.into_response();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let json = body_json(response).await;
        assert_eq!(json["error"]["code"], "INTERNAL_ERROR");
        assert_eq!(json["error"]["message"], "服务器内部错误");
        assert!(!json.to_string().contains("postgres"));
    }

    #[tokio::test]
    async fn conflict_and_not_found_shapes() {
        let conflict = AppError::conflict("USERNAME_TAKEN", "用户名已被占用").into_response();
        assert_eq!(conflict.status(), StatusCode::CONFLICT);
        assert_eq!(body_json(conflict).await["error"]["code"], "USERNAME_TAKEN");

        let not_found = AppError::NotFound("图书 42 不存在".into()).into_response();
        assert_eq!(not_found.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            body_json(not_found).await["error"]["message"],
            "图书 42 不存在"
        );
    }
}
