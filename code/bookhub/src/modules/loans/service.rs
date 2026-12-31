//! 借阅业务：所有状态变更都在事务内完成，业务规则与并发防护集中在 service 层。

use chrono::Utc;
use uuid::Uuid;

use crate::auth::extract::AuthUser;
use crate::cache;
use crate::error::AppError;
use crate::modules::reservations::{repo as reservations_repo, service as reservations_service};
use crate::pagination::PageResponse;
use crate::state::AppState;

use super::dto::{BorrowRequest, LoanListQuery, LoanResponse};
use super::model::compute_fine;
use super::repo::{self, LoanFilter};

const LOAN_STATUSES: [&str; 3] = ["active", "overdue", "returned"];

/// 借书：在一个事务内完成规则校验、选副本、创建借阅记录。
pub async fn borrow_book(
    state: &AppState,
    user_id: Uuid,
    payload: BorrowRequest,
) -> Result<LoanResponse, AppError> {
    let loan_cfg = &state.config.loan;
    let mut tx = state.db.begin().await?;

    // 1. 咨询锁：同一用户的借阅请求串行化（保证并发下额度/重复借阅检查仍然准确）
    repo::lock_user(&mut tx, user_id).await?;
    // 2. 图书级锁：为第 17 章的预约名额分配预留一致的锁顺序（用户锁 → 图书锁）
    repo::lock_book(&mut tx, payload.book_id).await?;

    // 3. 用户状态：令牌签发后账号可能被禁用，这里以数据库为准
    match repo::user_status(&mut tx, user_id).await?.as_deref() {
        Some("active") => {}
        Some(_) => return Err(AppError::forbidden("USER_DISABLED", "账号已被禁用")),
        None => return Err(AppError::unauthorized("USER_NOT_FOUND", "用户不存在")),
    }

    if !repo::book_exists(&mut tx, payload.book_id).await? {
        return Err(AppError::NotFound(format!(
            "图书 {} 不存在",
            payload.book_id
        )));
    }

    // 4. 业务规则检查
    let open_loans = repo::count_open_loans(&mut tx, user_id).await?;
    if open_loans >= loan_cfg.max_active_loans {
        return Err(AppError::conflict(
            "LOAN_LIMIT_EXCEEDED",
            format!("最多同时借阅 {} 本图书", loan_cfg.max_active_loans),
        ));
    }
    if repo::has_overdue_loans(&mut tx, user_id).await? {
        return Err(AppError::conflict(
            "OVERDUE_LOANS_EXIST",
            "有逾期未还的图书，请先归还后再借阅",
        ));
    }
    if repo::has_open_loan_for_book(&mut tx, user_id, payload.book_id).await? {
        return Err(AppError::conflict(
            "ALREADY_BORROWED",
            "你已借阅这本书且尚未归还",
        ));
    }

    // 5. 预约优先权：先在图书锁下清理过期的待取预约，再判断副本是否被预约预留
    reservations_repo::expire_overdue_ready(&mut tx, payload.book_id).await?;
    let own_ready =
        reservations_repo::find_ready_for_user_for_update(&mut tx, payload.book_id, user_id)
            .await?;
    if own_ready.is_none() {
        // 非预约持有人：可借副本必须多于未过期的 ready 预约数，否则副本已被预留
        let available = reservations_repo::count_available_copies(&mut tx, payload.book_id).await?;
        let active_ready = reservations_repo::count_active_ready(&mut tx, payload.book_id).await?;
        if active_ready > 0 && available <= active_ready {
            return Err(AppError::conflict(
                "BOOK_RESERVED",
                "该书的可借副本已被预约读者预留，请预约排队",
            ));
        }
    }

    // 6. 原子选副本：并发请求通过 SKIP LOCKED 各取各的副本
    let Some(copy_id) = repo::pick_available_copy(&mut tx, payload.book_id).await? else {
        return Err(AppError::conflict("NO_AVAILABLE_COPY", "暂无可借副本"));
    };

    // 7. 创建借阅记录：部分唯一索引 loans_copy_open_unique 作为最后一道防线
    let loan_id = Uuid::now_v7();
    if let Err(err) = repo::insert_loan(
        &mut tx,
        loan_id,
        user_id,
        payload.book_id,
        copy_id,
        loan_cfg.loan_days,
    )
    .await
    {
        return Err(map_loan_error(err));
    }
    // 借到书即视为预约目标已达成：把该用户在该书上的 waiting / ready 预约标记为 fulfilled
    reservations_repo::fulfill_open_reservations(&mut tx, payload.book_id, user_id).await?;

    let record = repo::find_record(&mut tx, loan_id)
        .await?
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("刚创建的借阅记录 {loan_id} 未找到")))?;
    tx.commit().await?;
    cache::invalidate_book(&state.redis, payload.book_id).await;
    crate::metrics::inc_loans_created();

    Ok(LoanResponse::from_record(
        record,
        loan_cfg.daily_fine_cents,
        Utc::now(),
    ))
}

/// 还书：本人或管理员可操作；逾期罚金在归还时结算。
pub async fn return_loan(
    state: &AppState,
    auth: &AuthUser,
    loan_id: Uuid,
) -> Result<LoanResponse, AppError> {
    let loan_cfg = &state.config.loan;
    let mut tx = state.db.begin().await?;

    let Some(loan) = repo::find_loan_for_update(&mut tx, loan_id).await? else {
        return Err(AppError::NotFound(format!("借阅记录 {loan_id} 不存在")));
    };
    if loan.user_id != auth.id && auth.role != "admin" {
        return Err(AppError::forbidden("FORBIDDEN", "只能归还自己的借阅"));
    }
    if loan.status == "returned" {
        return Err(AppError::conflict("LOAN_ALREADY_RETURNED", "该借阅已归还"));
    }

    let returned_at = Utc::now();
    let fine_cents = compute_fine(loan.due_at, returned_at, loan_cfg.daily_fine_cents);
    repo::close_loan(&mut tx, loan_id, returned_at, fine_cents).await?;
    repo::release_copy(&mut tx, loan.copy_id).await?;

    // 副本回到可借池后，若等待队列非空，按先来后到把队首提升为待取（限期取书）
    repo::lock_book(&mut tx, loan.book_id).await?;
    let _ = reservations_service::promote_next_waiting(
        &mut tx,
        loan.book_id,
        loan_cfg.reservation_hold_days,
    )
    .await?;

    let record = repo::find_record(&mut tx, loan_id)
        .await?
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("借阅记录 {loan_id} 在归还后消失")))?;
    tx.commit().await?;
    cache::invalidate_book(&state.redis, loan.book_id).await;
    crate::metrics::inc_loans_returned();

    Ok(LoanResponse::from_record(
        record,
        loan_cfg.daily_fine_cents,
        returned_at,
    ))
}

/// 续借：未逾期、未达续借上限，且在借记录加行锁后延长到期时间。
pub async fn renew_loan(
    state: &AppState,
    auth: &AuthUser,
    loan_id: Uuid,
) -> Result<LoanResponse, AppError> {
    let loan_cfg = &state.config.loan;
    let mut tx = state.db.begin().await?;

    let Some(loan) = repo::find_loan_for_update(&mut tx, loan_id).await? else {
        return Err(AppError::NotFound(format!("借阅记录 {loan_id} 不存在")));
    };
    if loan.user_id != auth.id && auth.role != "admin" {
        return Err(AppError::forbidden("FORBIDDEN", "只能续借自己的借阅"));
    }
    if loan.status == "returned" {
        return Err(AppError::conflict(
            "LOAN_ALREADY_RETURNED",
            "已归还的借阅不能续借",
        ));
    }
    if loan.due_at <= Utc::now() {
        return Err(AppError::conflict(
            "LOAN_OVERDUE",
            "借阅已逾期，不能续借，请先归还",
        ));
    }
    if loan.renew_count >= loan_cfg.max_renews {
        return Err(AppError::conflict(
            "RENEW_LIMIT_REACHED",
            format!("每笔借阅最多续借 {} 次", loan_cfg.max_renews),
        ));
    }

    // 有读者排队或待取时不允许续借（先锁图书，与借书/还书的锁顺序一致）
    repo::lock_book(&mut tx, loan.book_id).await?;
    if reservations_repo::has_blocking_reservations(&mut tx, loan.book_id).await? {
        return Err(AppError::conflict(
            "RESERVATION_EXISTS",
            "该书有其他读者预约，不能续借",
        ));
    }

    repo::extend_due_date(&mut tx, loan_id, loan_cfg.loan_days).await?;

    let record = repo::find_record(&mut tx, loan_id)
        .await?
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("借阅记录 {loan_id} 在续借后消失")))?;
    tx.commit().await?;

    Ok(LoanResponse::from_record(
        record,
        loan_cfg.daily_fine_cents,
        Utc::now(),
    ))
}

/// 借阅列表（"我的借阅" 与管理员列表共用）。
pub async fn list_loans(
    state: &AppState,
    filter: LoanFilter<'_>,
    query: &LoanListQuery,
) -> Result<PageResponse<LoanResponse>, AppError> {
    if let Some(status) = filter.status
        && !LOAN_STATUSES.contains(&status)
    {
        return Err(AppError::bad_request(
            "INVALID_STATUS",
            "status 只能是 active / overdue / returned",
        ));
    }
    let pagination = query.pagination();
    let (page, page_size) = pagination.normalized();
    let page_data = repo::list(&state.db, &filter, page, page_size).await?;

    let now = Utc::now();
    let daily_fine_cents = state.config.loan.daily_fine_cents;
    Ok(PageResponse {
        items: page_data
            .items
            .into_iter()
            .map(|record| LoanResponse::from_record(record, daily_fine_cents, now))
            .collect(),
        total: page_data.total,
        page: page_data.page,
        page_size: page_data.page_size,
    })
}

fn map_loan_error(err: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db_err) = &err
        && db_err.code().as_deref() == Some("23505")
    {
        return AppError::conflict("COPY_ALREADY_BORROWED", "副本刚被其他读者借走，请重试");
    }
    AppError::Database(err)
}
