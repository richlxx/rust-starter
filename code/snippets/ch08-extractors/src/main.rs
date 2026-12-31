use ch08_extractors::{AppState, app};

#[tokio::main]
async fn main() {
    let state = AppState::new();
    state.insert("The Rust Programming Language", "Steve Klabnik");
    state.insert("Programming Rust", "Jim Blandy");

    let addr = "127.0.0.1:3001";
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("无法监听 3001 端口");
    println!("ch08-extractors 已启动：http://{addr}/api/v1/books");
    axum::serve(listener, app(state))
        .await
        .expect("服务器异常退出");
}
