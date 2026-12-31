use chrono::{DateTime, TimeDelta, Utc};
use sqlx::FromRow;
use uuid::Uuid;

/// `loans` 表的原始行，写入路径（加锁、状态迁移）直接使用它。
#[derive(Debug, Clone, FromRow)]
pub struct Loan {
    pub id: Uuid,
    pub user_id: Uuid,
    pub book_id: Uuid,
    pub copy_id: Uuid,
    pub status: String,
    pub borrowed_at: DateTime<Utc>,
    pub due_at: DateTime<Utc>,
    pub returned_at: Option<DateTime<Utc>>,
    pub renew_count: i32,
    pub overdue_fine_cents: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 带用户名、书名、条码的借阅视图（对应 `LOAN_VIEW_SELECT`）。
#[derive(Debug, Clone, FromRow)]
pub struct LoanRecord {
    pub id: Uuid,
    pub user_id: Uuid,
    pub username: String,
    pub book_id: Uuid,
    pub book_title: String,
    pub copy_id: Uuid,
    pub barcode: String,
    pub status: String,
    pub borrowed_at: DateTime<Utc>,
    pub due_at: DateTime<Utc>,
    pub returned_at: Option<DateTime<Utc>>,
    pub renew_count: i32,
    pub overdue_fine_cents: i64,
}

/// 计算逾期罚金：不足一天按一天（向上取整），返回分。
pub fn compute_fine(due_at: DateTime<Utc>, end: DateTime<Utc>, daily_fine_cents: i64) -> i64 {
    if end <= due_at {
        return 0;
    }
    let overdue = end - due_at;
    let mut days = overdue.num_days();
    // 只要超过整天的部分还有哪怕 1 纳秒，也按多一天计；直接 num_seconds() 会漏掉亚秒级逾期
    if overdue - TimeDelta::days(days) > TimeDelta::zero() {
        days += 1;
    }
    days * daily_fine_cents
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    fn base() -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap()
    }

    #[test]
    fn no_fine_before_due() {
        assert_eq!(compute_fine(base(), base() - TimeDelta::seconds(1), 100), 0);
        assert_eq!(compute_fine(base(), base(), 100), 0);
    }

    #[test]
    fn partial_day_counts_as_full_day() {
        assert_eq!(
            compute_fine(base(), base() + TimeDelta::seconds(1), 100),
            100
        );
        assert_eq!(
            compute_fine(base(), base() + TimeDelta::hours(24), 100),
            100
        );
        assert_eq!(
            compute_fine(
                base(),
                base() + TimeDelta::hours(24) + TimeDelta::seconds(1),
                100
            ),
            200
        );
    }

    #[test]
    fn multiple_days() {
        assert_eq!(compute_fine(base(), base() + TimeDelta::days(3), 100), 300);
    }
}
