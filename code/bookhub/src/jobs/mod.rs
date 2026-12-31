//! 后台定时任务：逾期扫描、预约过期清理、每日统计聚合。
//!
//! 多实例部署时，每个实例都会启动调度循环，但每个任务在事务内先尝试获取
//! PostgreSQL 事务级咨询锁（`pg_try_advisory_xact_lock`），只有抢到锁的实例真正执行，
//! 其余实例直接跳过；配合幂等 SQL，既不会重复处理，也不依赖外部调度器。

pub mod overdue;
pub mod reservation_sweep;
pub mod scheduler;
pub mod stats;

use sqlx::PgConnection;

/// 尝试获取名为 `job` 的事务级咨询锁；事务结束（提交/回滚）自动释放。
pub async fn try_lock(conn: &mut PgConnection, job: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("job:{job}"))
        .fetch_one(&mut *conn)
        .await
}

pub use scheduler::spawn_scheduler;
