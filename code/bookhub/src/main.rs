use bookhub::build_router;
use tokio::signal;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "bookhub=debug,tower_http=debug".into()),
        )
        .init();

    let addr = "127.0.0.1:3000";
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| panic!("无法监听 {addr}: {e}"));
    tracing::info!(%addr, "BookHub 已启动：http://{addr}/health/live");

    axum::serve(listener, build_router())
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("服务器异常退出");
    tracing::info!("BookHub 已优雅退出");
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
