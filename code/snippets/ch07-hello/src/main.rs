use ch07_hello::app;

#[tokio::main]
async fn main() {
    let addr = "127.0.0.1:3000";
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| panic!("无法监听 {addr}: {e}"));
    println!("BookHub 起步服务已启动：http://{addr}");
    axum::serve(listener, app()).await.expect("服务器异常退出");
}
