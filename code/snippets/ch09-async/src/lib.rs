//! 第 9 章示例：异步 Rust 与 Tokio 实战。
//!
//! ## 为什么不能跨 `.await` 持有 `std::sync::MutexGuard`（`compile_fail`）
//!
//! ```compile_fail
//! use std::sync::Mutex;
//!
//! async fn hold_guard() {
//!     let mutex = Mutex::new(0);
//!     let mut guard = mutex.lock().unwrap();
//!     tokio::time::sleep(std::time::Duration::from_millis(1)).await;
//!     *guard += 1;
//! }
//!
//! fn require_send<T: Send>(_: T) {}
//!
//! fn main() {
//!     require_send(hold_guard()); // 编译错误：future cannot be sent between threads safely
//! }
//! ```

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Semaphore;

/// 模拟 CPU 密集任务（例如密码哈希）：同步循环“烧 CPU”，在 async 上下文里必须放进 `spawn_blocking`。
fn cpu_heavy(input: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for _ in 0..10_000 {
        for byte in input.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

/// 把阻塞计算交给 Tokio 的阻塞线程池，不占用异步工作线程。
pub async fn hash_in_blocking(input: String) -> u64 {
    tokio::task::spawn_blocking(move || cpu_heavy(&input))
        .await
        .expect("blocking task panicked")
}

/// 给任意 Future 加超时：超时返回 `None`，成功返回值。
pub async fn with_timeout<F, T>(duration: Duration, future: F) -> Option<T>
where
    F: std::future::Future<Output = T>,
{
    tokio::time::timeout(duration, future).await.ok()
}

/// 用 `select!` 等待最先就绪的任务（“谁先回来用谁”）。
pub async fn first_ready() -> &'static str {
    let fast = async {
        tokio::time::sleep(Duration::from_millis(5)).await;
        "fast"
    };
    let slow = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        "slow"
    };
    tokio::select! {
        winner = fast => winner,
        winner = slow => winner,
    }
}

/// 用 `Semaphore` 限制并发度：同时最多 `limit` 个任务在执行，结果保持与输入同序。
pub async fn parallel_squares(jobs: &[u32], limit: usize) -> Vec<u32> {
    assert!(limit > 0, "并发上限必须大于 0");
    let semaphore = Arc::new(Semaphore::new(limit));
    let mut handles = Vec::with_capacity(jobs.len());
    for &job in jobs {
        let semaphore = Arc::clone(&semaphore);
        handles.push(tokio::spawn(async move {
            let _permit = semaphore.acquire_owned().await.expect("semaphore closed");
            tokio::time::sleep(Duration::from_millis(5)).await;
            job * job
        }));
    }
    let mut results = Vec::with_capacity(handles.len());
    for handle in handles {
        results.push(handle.await.expect("worker panicked"));
    }
    results
}
