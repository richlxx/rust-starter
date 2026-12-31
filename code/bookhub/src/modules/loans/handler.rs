use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use uuid::Uuid;

use crate::auth::extract::{AdminUser, AuthUser};
use crate::error::AppError;
use crate::pagination::PageResponse;
use crate::state::AppState;

use super::dto::{BorrowRequest, LoanListQuery, LoanResponse};
use super::repo::LoanFilter;
use super::service;

/// `POST /api/v1/loans` —— 借书
#[utoipa::path(
    post,
    path = "/api/v1/loans",
    tag = "loans",
    security(("bearer_auth" = [])),
    request_body = BorrowRequest,
    params((
        "Idempotency-Key" = Option<String>,
        Header,
        description = "幂等键（1~64 位字母/数字/连字符/下划线）；网络重试时复用同一个值，服务端会重放首次响应"
    )),
    responses(
        (status = 201, description = "借阅创建成功（重放时带 Idempotent-Replayed: true）", body = LoanResponse),
        (status = 401, description = "未认证", body = crate::error::ErrorResponse),
        (status = 403, description = "账号被禁用（USER_DISABLED）", body = crate::error::ErrorResponse),
        (status = 404, description = "图书不存在", body = crate::error::ErrorResponse),
        (status = 409, description = "业务冲突：NO_AVAILABLE_COPY / LOAN_LIMIT_EXCEEDED / OVERDUE_LOANS_EXIST / ALREADY_BORROWED / BOOK_RESERVED / IDEMPOTENCY_KEY_REUSED / IDEMPOTENCY_IN_PROGRESS", body = crate::error::ErrorResponse),
    )
)]
pub async fn borrow(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(payload): Json<BorrowRequest>,
) -> Result<(StatusCode, Json<LoanResponse>), AppError> {
    let loan = service::borrow_book(&state, auth.id, payload).await?;
    Ok((StatusCode::CREATED, Json(loan)))
}

/// `POST /api/v1/loans/{id}/return` —— 还书
#[utoipa::path(
    post,
    path = "/api/v1/loans/{id}/return",
    tag = "loans",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "借阅 id")),
    responses(
        (status = 200, description = "归还成功（结算逾期罚金）", body = LoanResponse),
        (status = 403, description = "只能归还自己的借阅", body = crate::error::ErrorResponse),
        (status = 404, description = "借阅不存在", body = crate::error::ErrorResponse),
        (status = 409, description = "借阅已归还（LOAN_ALREADY_RETURNED）", body = crate::error::ErrorResponse),
    )
)]
pub async fn return_loan(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<LoanResponse>, AppError> {
    Ok(Json(service::return_loan(&state, &auth, id).await?))
}

/// `POST /api/v1/loans/{id}/renew` —— 续借
#[utoipa::path(
    post,
    path = "/api/v1/loans/{id}/renew",
    tag = "loans",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "借阅 id")),
    responses(
        (status = 200, description = "续借成功（到期时间延长 loan_days 天）", body = LoanResponse),
        (status = 403, description = "只能续借自己的借阅", body = crate::error::ErrorResponse),
        (status = 404, description = "借阅不存在", body = crate::error::ErrorResponse),
        (status = 409, description = "LOAN_ALREADY_RETURNED / LOAN_OVERDUE / RENEW_LIMIT_REACHED / RESERVATION_EXISTS", body = crate::error::ErrorResponse),
    )
)]
pub async fn renew(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<LoanResponse>, AppError> {
    Ok(Json(service::renew_loan(&state, &auth, id).await?))
}

/// `GET /api/v1/users/me/loans` —— 我的借阅
#[utoipa::path(
    get,
    path = "/api/v1/users/me/loans",
    tag = "loans",
    security(("bearer_auth" = [])),
    params(LoanListQuery),
    responses(
        (status = 200, description = "我的借阅分页列表", body = crate::pagination::PageResponse<LoanResponse>),
        (status = 400, description = "status 过滤值非法", body = crate::error::ErrorResponse),
    )
)]
pub async fn list_mine(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<LoanListQuery>,
) -> Result<Json<PageResponse<LoanResponse>>, AppError> {
    let filter = LoanFilter {
        user_id: Some(auth.id),
        book_id: query.book_id,
        status: query.status.as_deref(),
    };
    Ok(Json(service::list_loans(&state, filter, &query).await?))
}

/// `GET /api/v1/loans` —— 借阅列表（管理员）
#[utoipa::path(
    get,
    path = "/api/v1/loans",
    tag = "loans",
    security(("bearer_auth" = [])),
    params(LoanListQuery),
    responses(
        (status = 200, description = "借阅分页列表", body = crate::pagination::PageResponse<LoanResponse>),
        (status = 403, description = "需要管理员权限", body = crate::error::ErrorResponse),
    )
)]
pub async fn admin_list(
    State(state): State<AppState>,
    _admin: AdminUser,
    Query(query): Query<LoanListQuery>,
) -> Result<Json<PageResponse<LoanResponse>>, AppError> {
    let filter = LoanFilter {
        user_id: query.user_id,
        book_id: query.book_id,
        status: query.status.as_deref(),
    };
    Ok(Json(service::list_loans(&state, filter, &query).await?))
}
