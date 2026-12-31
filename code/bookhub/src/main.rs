use bookhub::build_router;

#[tokio::main]
async fn main() {
    let addr = "127.0.0.1:3000";
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| panic!("无法监听 {addr}: {e}"));
    println!("BookHub 已启动：http://{addr}/health/live");
    axum::serve(listener, build_router()).await.expect("服务器异常退出");
}
