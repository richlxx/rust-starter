//! OpenAPI 3.1 文档定义（utoipa 6）与 Swagger UI 装配。
//!
//! - `GET /api-docs/openapi.json`：导出的 OpenAPI JSON，可用于生成客户端或接入网关；
//! - `GET /swagger-ui/`：交互式 Swagger UI（由 utoipa-swagger-ui 提供静态资源）。

use utoipa::OpenApi;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};

pub struct SecurityAddon;

impl utoipa::Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "bearer_auth",
                SecurityScheme::Http(
                    HttpBuilder::new()
                        .scheme(HttpAuthScheme::Bearer)
                        .bearer_format("JWT")
                        .description(Some("`Authorization: Bearer <access_token>`"))
                        .build(),
                ),
            );
        }
    }
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "BookHub API",
        version = "0.1.0",
        description = "图书借阅系统 BookHub 的 HTTP API 文档：覆盖认证、目录、借阅、预约、评价、审计等全部接口。"
    ),
    paths(
        crate::routes::live,
        crate::routes::ready,
        crate::modules::users::handler::register,
        crate::modules::users::handler::login,
        crate::modules::users::handler::refresh,
        crate::modules::users::handler::logout,
        crate::modules::users::handler::me,
        crate::modules::authors::handler::list,
        crate::modules::authors::handler::get,
        crate::modules::authors::handler::create,
        crate::modules::authors::handler::update,
        crate::modules::authors::handler::delete,
        crate::modules::categories::handler::list,
        crate::modules::categories::handler::get,
        crate::modules::categories::handler::create,
        crate::modules::categories::handler::update,
        crate::modules::categories::handler::delete,
        crate::modules::books::handler::list,
        crate::modules::books::handler::hot,
        crate::modules::books::handler::get,
        crate::modules::books::handler::create,
        crate::modules::books::handler::update,
        crate::modules::books::handler::delete,
        crate::modules::books::handler::upload_cover,
        crate::modules::copies::handler::list,
        crate::modules::copies::handler::create,
        crate::modules::copies::handler::update_status,
        crate::modules::loans::handler::borrow,
        crate::modules::loans::handler::return_loan,
        crate::modules::loans::handler::renew,
        crate::modules::loans::handler::list_mine,
        crate::modules::loans::handler::admin_list,
        crate::modules::reviews::handler::list_by_book,
        crate::modules::reviews::handler::create,
        crate::modules::reviews::handler::update,
        crate::modules::reviews::handler::delete,
        crate::modules::reservations::handler::create,
        crate::modules::reservations::handler::cancel,
        crate::modules::reservations::handler::list_mine,
        crate::modules::reservations::handler::admin_list,
        crate::modules::audit::handler::list,
        crate::modules::stats::handler::overview,
    ),
    components(schemas(
        crate::error::ErrorResponse,
        crate::error::ErrorBody,
        crate::pagination::PageResponse<crate::modules::books::dto::BookResponse>,
        crate::modules::users::dto::RegisterRequest,
        crate::modules::users::dto::LoginRequest,
        crate::modules::users::dto::UserResponse,
        crate::modules::users::dto::TokenResponse,
        crate::modules::users::dto::RefreshRequest,
        crate::modules::authors::dto::CreateAuthorRequest,
        crate::modules::authors::dto::UpdateAuthorRequest,
        crate::modules::authors::dto::AuthorResponse,
        crate::modules::categories::dto::CreateCategoryRequest,
        crate::modules::categories::dto::UpdateCategoryRequest,
        crate::modules::categories::dto::CategoryResponse,
        crate::modules::books::dto::BookListQuery,
        crate::modules::books::dto::HotBooksQuery,
        crate::modules::books::dto::BookSort,
        crate::modules::books::dto::CreateBookRequest,
        crate::modules::books::dto::UpdateBookRequest,
        crate::modules::books::dto::BookResponse,
        crate::modules::copies::dto::CreateCopyRequest,
        crate::modules::copies::dto::UpdateCopyStatusRequest,
        crate::modules::copies::dto::CopyResponse,
        crate::modules::loans::dto::BorrowRequest,
        crate::modules::loans::dto::LoanListQuery,
        crate::modules::loans::dto::LoanResponse,
        crate::modules::reviews::dto::CreateReviewRequest,
        crate::modules::reviews::dto::UpdateReviewRequest,
        crate::modules::reviews::dto::ReviewListQuery,
        crate::modules::reviews::dto::ReviewResponse,
        crate::modules::reservations::dto::CreateReservationRequest,
        crate::modules::reservations::dto::ReservationListQuery,
        crate::modules::reservations::dto::ReservationResponse,
        crate::modules::audit::dto::AuditLogQuery,
        crate::modules::audit::dto::AuditLogResponse,
        crate::modules::stats::dto::StatsOverviewResponse,
        crate::modules::stats::dto::RealtimeStats,
        crate::modules::stats::dto::DailyStatsResponse,
    )),
    modifiers(&SecurityAddon)
)]
pub struct ApiDoc;
