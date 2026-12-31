//! 预约业务：入队、取消、列表，以及在持有图书锁时把队首等待者提升为待取。

use sqlx::PgConnection;
use uuid::Uuid;

use crate::auth::extract::AuthUser;
use crate::error::AppError;
use crate::pagination::PageResponse;
use crate::state::AppState;

use super::dto::{CreateReservationRequest, ReservationListQuery, ReservationResponse};
use super::repo::{self, ReservationFilter};

const RESERVATION_STATUSES: [&str; 5] = ["waiting", "ready", "fulfilled", "cancelled", "expired"];

pub async fn create(
    state: &AppState,
    auth: &AuthUser,
    payload: CreateReservationRequest,
) -> Result<ReservationResponse, AppError> {
    let book_id = payload.book_id;
    let mut tx = state.db.begin().await?;
    crate::modules::loans::repo::lock_book(&mut tx, book_id).await?;

    if !repo::book_exists(&mut tx, book_id).await? {
        return Err(AppError::NotFound(format!("图书 {book_id} 不存在")));
    }
    // 先惰性清理过期未取的预约，保证“可借副本 vs 待取预约”的判断准确
    repo::expire_overdue_ready(&mut tx, book_id).await?;

    if crate::modules::loans::repo::has_open_loan_for_book(&mut tx, auth.id, book_id).await? {
        return Err(AppError::conflict(
            "ALREADY_BORROWED",
            "你已借阅这本书，无需预约",
        ));
    }
    if repo::has_open_reservation(&mut tx, book_id, auth.id).await? {
        return Err(AppError::conflict(
            "ALREADY_RESERVED",
            "你已预约这本书，请勿重复预约",
        ));
    }
    let available = repo::count_available_copies(&mut tx, book_id).await?;
    let active_ready = repo::count_active_ready(&mut tx, book_id).await?;
    if available > active_ready {
        return Err(AppError::conflict(
            "COPIES_AVAILABLE",
            "当前有可借副本，请直接借阅，无需预约",
        ));
    }

    let reservation_id = Uuid::now_v7();
    if let Err(err) = repo::insert(&mut tx, reservation_id, book_id, auth.id).await {
        return Err(map_reservation_error(err));
    }
    let record = repo::find_record(&mut tx, reservation_id)
        .await?
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("预约 {reservation_id} 创建后未找到")))?;
    tx.commit().await?;
    Ok(record.into())
}

pub async fn cancel(
    state: &AppState,
    auth: &AuthUser,
    reservation_id: Uuid,
) -> Result<ReservationResponse, AppError> {
    let hold_days = state.config.loan.reservation_hold_days;
    let mut tx = state.db.begin().await?;

    // 先拿图书锁、再锁预约行：与借书/还书/入队保持全局一致的锁顺序。
    // 不加锁的 book_id 预读只用于确定锁键，随后会在行锁下重新读取完整记录。
    let Some(book_id) = repo::find_book_id(&mut tx, reservation_id).await? else {
        return Err(AppError::NotFound(format!("预约 {reservation_id} 不存在")));
    };
    crate::modules::loans::repo::lock_book(&mut tx, book_id).await?;
    let Some(reservation) = repo::find_for_update(&mut tx, reservation_id).await? else {
        return Err(AppError::NotFound(format!("预约 {reservation_id} 不存在")));
    };

    if reservation.user_id != auth.id && auth.role != "admin" {
        return Err(AppError::forbidden("FORBIDDEN", "只能取消自己的预约"));
    }
    if reservation.status != "waiting" && reservation.status != "ready" {
        return Err(AppError::conflict(
            "INVALID_RESERVATION_STATUS",
            "该预约已结束，无法取消",
        ));
    }

    repo::cancel(&mut tx, reservation_id).await?;
    if reservation.status == "ready" {
        // 取消了一个待取名额：如果还有“未被认领”的可借副本，顺延给队首等待者
        let _ = promote_next_waiting(&mut tx, book_id, hold_days).await?;
    }

    let record = repo::find_record(&mut tx, reservation_id)
        .await?
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("预约 {reservation_id} 取消后未找到")))?;
    tx.commit().await?;
    Ok(record.into())
}

pub async fn list_reservations(
    state: &AppState,
    filter: ReservationFilter<'_>,
    query: &ReservationListQuery,
) -> Result<PageResponse<ReservationResponse>, AppError> {
    if let Some(status) = filter.status
        && !RESERVATION_STATUSES.contains(&status)
    {
        return Err(AppError::bad_request(
            "INVALID_STATUS",
            "status 只能是 waiting / ready / fulfilled / cancelled / expired",
        ));
    }
    let pagination = query.pagination();
    let (page, page_size) = pagination.normalized();
    let data = repo::list(&state.db, &filter, page, page_size).await?;
    Ok(PageResponse {
        items: data.items.into_iter().map(Into::into).collect(),
        total: data.total,
        page: data.page,
        page_size: data.page_size,
    })
}

/// 在调用方已持有图书级咨询锁的前提下：若存在未被 `ready` 预约认领的可借副本，
/// 把队首的 `waiting` 预约提升为 `ready` 并设置取书期限。
///
/// 借阅模块的还书流程与预约取消流程都复用这个函数。
pub async fn promote_next_waiting(
    conn: &mut PgConnection,
    book_id: Uuid,
    hold_days: i64,
) -> Result<Option<Uuid>, sqlx::Error> {
    let available = repo::count_available_copies(&mut *conn, book_id).await?;
    let active_ready = repo::count_active_ready(&mut *conn, book_id).await?;
    if available <= active_ready {
        return Ok(None);
    }
    let Some(next) = repo::next_waiting_for_update(&mut *conn, book_id).await? else {
        return Ok(None);
    };
    repo::promote_ready(&mut *conn, next.id, hold_days).await?;
    Ok(Some(next.id))
}

fn map_reservation_error(err: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db_err) = &err {
        if db_err.code().as_deref() == Some("23505") {
            return AppError::conflict("ALREADY_RESERVED", "你已预约这本书，请勿重复预约");
        }
        if db_err.code().as_deref() == Some("23503") {
            return AppError::NotFound("关联的图书或用户不存在".to_owned());
        }
    }
    AppError::Database(err)
}
