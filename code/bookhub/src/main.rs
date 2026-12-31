use bookhub::cache;
use bookhub::config::AppConfig;
use bookhub::db;
use bookhub::state::AppState;
use bookhub::{build_router, telemetry};
use tokio::signal;

#[tokio::main]
async fn main() {
    let telemetry_guard = telemetry::init_telemetry();

    let config = match AppConfig::load() {
        Ok(config) => config,
        Err(err) => {
            eprintln!("加载配置失败：{err}");
            std::process::exit(1);
        }
    };
    let addr = config.addr();
    let env = config.app.env.clone();

    let pool = match db::connect(&config.database) {
        Ok(pool) => pool,
        Err(err) => {
            eprintln!("数据库配置无效：{err}");
            std::process::exit(1);
        }
    };
    if let Err(err) = db::ping(&pool).await {
        eprintln!("无法连接数据库：{err}");
        std::process::exit(1);
    }
    if let Err(err) = db::migrate(&pool).await {
        eprintln!("数据库迁移失败：{err}");
        std::process::exit(1);
    }
    tracing::info!("数据库连接就绪，迁移已应用");

    let redis = match cache::connect(&config.redis.url).await {
        Ok(redis) => redis,
        Err(err) => {
            eprintln!("无法连接 Redis：{err}");
            std::process::exit(1);
        }
    };
    tracing::info!("Redis 连接就绪");

    let state = AppState::new(config, pool, redis);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|e| panic!("无法监听 {addr}: {e}"));
    tracing::info!(%addr, %env, "BookHub 已启动：http://{addr}/health/live");

    // 后台定时任务：与 HTTP 服务共享同一个 AppState，通过 CancellationToken 优雅停止
    let cancel = tokio_util::sync::CancellationToken::new();
    let job_handles = bookhub::jobs::spawn_scheduler(state.clone(), cancel.clone());
    let router = build_router(state);

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("服务器异常退出");

    cancel.cancel();
    for handle in job_handles {
        let _ = handle.await;
    }
    tracing::info!("BookHub 已优雅退出");
    telemetry_guard.shutdown().await;
}

/// 等待 Ctrl+C 或 SIGTERM（docker stop / Kubernetes 默认发送 SIGTERM）。
async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c().await.expect("无法监听 Ctrl+C 信号");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("无法监听 SIGTERM 信号")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("收到关闭信号，开始优雅关闭（等待进行中的请求完成）…");
}
