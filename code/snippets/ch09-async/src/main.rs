use std::time::{Duration, Instant};

use ch09_async::{first_ready, hash_in_blocking, parallel_squares, with_timeout};

#[tokio::main]
async fn main() {
    // 三个 50ms 的 sleep 用 join! 并发等待，总耗时约 50ms 而不是 150ms
    let start = Instant::now();
    tokio::join!(
        tokio::time::sleep(Duration::from_millis(50)),
        tokio::time::sleep(Duration::from_millis(50)),
        tokio::time::sleep(Duration::from_millis(50)),
    );
    println!("三个 50ms sleep 并发执行总耗时约 {:?}", start.elapsed());

    println!(
        "blocking hash = {:#x}",
        hash_in_blocking("bookhub".to_string()).await
    );

    let slow = tokio::time::sleep(Duration::from_millis(50));
    println!(
        "timeout(10ms, 50ms sleep) = {:?}",
        with_timeout(Duration::from_millis(10), slow).await
    );

    println!("first_ready = {}", first_ready().await);
    println!(
        "squares = {:?}",
        parallel_squares(&[1, 2, 3, 4, 5], 2).await
    );
}
