use ch10_layers::{AppState, app};

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter("info,tower_http=debug")
        .init();

    let addr = "127.0.0.1:3002";
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("无法监听 3002 端口");
    println!("ch10-layers 已启动：http://{addr}/info");
    axum::serve(listener, app(AppState::new("secret-key")))
        .await
        .expect("服务器异常退出");
}
