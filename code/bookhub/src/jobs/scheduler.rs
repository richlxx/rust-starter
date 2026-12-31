//! 后台任务调度循环：每个任务一个 Tokio 任务 + 固定间隔触发 + CancellationToken 优雅退出。
//!
//! 生产环境如果任务变多、需要 cron 表达式 / 重试 / 分布式队列，可以迁移到 apalis、
//! tokio-cron-scheduler 或外置 K8s CronJob；核心隔离原则不变：任务逻辑本身幂等、并发安全。

use std::future::Future;
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::state::AppState;

use super::{overdue, reservation_sweep, stats};

/// 启动所有后台任务，返回 JoinHandle 列表；收到 `cancel` 信号后循环退出。
pub fn spawn_scheduler(state: AppState, cancel: CancellationToken) -> Vec<JoinHandle<()>> {
    if !state.config.jobs.enabled {
        tracing::info!("后台任务已禁用（jobs.enabled = false）");
        return Vec::new();
    }
    let jobs = state.config.jobs.clone();

    let overdue_handle = {
        let state = state.clone();
        spawn_loop(
            "overdue_scan",
            Duration::from_secs(jobs.overdue_scan_interval_secs),
            cancel.clone(),
            move || {
                let state = state.clone();
                async move {
                    match overdue::scan(&state).await {
                        Ok(Some(count)) if count > 0 => {
                            tracing::info!(job = "overdue_scan", affected = count, "逾期扫描完成");
                        }
                        Ok(_) => {}
                        Err(err) => {
                            tracing::error!(job = "overdue_scan", error = %err, "逾期扫描失败");
                        }
                    }
                }
            },
        )
    };

    let reservation_handle = {
        let state = state.clone();
        spawn_loop(
            "reservation_sweep",
            Duration::from_secs(jobs.reservation_sweep_interval_secs),
            cancel.clone(),
            move || {
                let state = state.clone();
                async move {
                    match reservation_sweep::sweep(&state).await {
                        Ok(Some(summary)) if summary.expired > 0 || summary.promoted > 0 => {
                            tracing::info!(
                                job = "reservation_sweep",
                                expired = summary.expired,
                                promoted = summary.promoted,
                                "预约过期清理完成"
                            );
                        }
                        Ok(_) => {}
                        Err(err) => {
                            tracing::error!(job = "reservation_sweep", error = %err, "预约过期清理失败");
                        }
                    }
                }
            },
        )
    };

    let stats_handle = {
        let state = state.clone();
        spawn_loop(
            "stats_rollup",
            Duration::from_secs(jobs.stats_rollup_interval_secs),
            cancel.clone(),
            move || {
                let state = state.clone();
                async move {
                    match stats::rollup_yesterday(&state).await {
                        Ok(Some(day)) => {
                            tracing::info!(
                                job = "stats_rollup",
                                date = %day.stat_date,
                                "每日统计聚合完成"
                            );
                        }
                        Ok(None) => {}
                        Err(err) => {
                            tracing::error!(job = "stats_rollup", error = %err, "每日统计聚合失败");
                        }
                    }
                }
            },
        )
    };

    vec![overdue_handle, reservation_handle, stats_handle]
}

fn spawn_loop<F, Fut>(
    name: &'static str,
    period: Duration,
    cancel: CancellationToken,
    mut job: F,
) -> JoinHandle<()>
where
    F: FnMut() -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(period);
        // 某次执行超时（例如数据库抖动）时跳过错过的 tick，避免积压后连续突发补跑
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        tracing::info!(
            job = name,
            interval_secs = period.as_secs(),
            "后台任务循环已启动"
        );
        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    tracing::info!(job = name, "后台任务收到取消信号，已停止");
                    break;
                }
                _ = ticker.tick() => {
                    job().await;
                }
            }
        }
    })
}
