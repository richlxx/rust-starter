//! 第 6 章示例：线程并发与 async/await 入门。
//!
//! ## 类型系统如何拦截跨线程错误（`compile_fail`）
//!
//! ```compile_fail
//! use std::rc::Rc;
//!
//! let shared = Rc::new(5);
//! std::thread::spawn(move || {
//!     println!("{shared}"); // 编译错误：`Rc<i32>` cannot be sent between threads safely
//! });
//! ```
//!
//! ```compile_fail
//! use std::cell::RefCell;
//! use std::thread;
//!
//! let counter = RefCell::new(0);
//! thread::scope(|scope| {
//!     scope.spawn(|| *counter.borrow_mut() += 1); // 编译错误：`RefCell<i32>` cannot be shared between threads safely
//!     scope.spawn(|| *counter.borrow_mut() += 1);
//! });
//! ```

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;

fn assert_send_sync<T: Send + Sync>() {}

/// 编译期检查：这些常用类型都满足 `Send + Sync`，可以安全跨线程使用。
pub fn send_sync_markers() {
    assert_send_sync::<i32>();
    assert_send_sync::<String>();
    assert_send_sync::<Arc<Mutex<Vec<u8>>>>();
    assert_send_sync::<tokio::sync::Mutex<u64>>();
}

/// `Arc<Mutex<T>>`：跨线程共享并修改计数器。
pub fn mutex_counter(threads: usize, increments_per_thread: usize) -> usize {
    let counter = Arc::new(Mutex::new(0usize));
    let mut handles = Vec::with_capacity(threads);
    for _ in 0..threads {
        let counter = Arc::clone(&counter);
        handles.push(thread::spawn(move || {
            for _ in 0..increments_per_thread {
                *counter.lock().expect("mutex poisoned") += 1;
            }
        }));
    }
    for handle in handles {
        handle.join().expect("worker panicked");
    }
    *counter.lock().expect("mutex poisoned")
}

/// `thread::scope` 允许线程借用局部数据，无需 `Arc` 或 `'static`。
pub fn scoped_sum(values: &[i64]) -> i64 {
    if values.is_empty() {
        return 0;
    }
    let mid = values.len() / 2;
    let (left, right) = values.split_at(mid);
    thread::scope(|scope| {
        let l = scope.spawn(|| left.iter().sum::<i64>());
        let r = scope.spawn(|| right.iter().sum::<i64>());
        l.join().expect("left worker panicked") + r.join().expect("right worker panicked")
    })
}

/// `mpsc` channel：多个生产者向一个消费者发送消息，返回收到的消息总数。
pub fn channel_total_producers(producers: usize, per_producer: usize) -> usize {
    let (tx, rx) = mpsc::channel::<usize>();
    for p in 0..producers {
        let tx = tx.clone();
        thread::spawn(move || {
            for i in 0..per_producer {
                if tx.send(p * 100 + i).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx); // 释放主线程手里的发送端，否则 rx 永远等不到“所有发送端关闭”
    rx.iter().count()
}

/// Tokio 异步任务：并发“抓取”一批条目，再按输入顺序汇总结果。
/// 每个任务用 `tokio::time::sleep` 模拟一次网络 IO。
pub async fn simulated_fetch_all(ids: &[u32]) -> Vec<u32> {
    let mut handles = Vec::with_capacity(ids.len());
    for &id in ids {
        handles.push(tokio::spawn(async move {
            let delay = std::time::Duration::from_millis(u64::from(id % 3) * 10);
            tokio::time::sleep(delay).await;
            id * 10
        }));
    }
    let mut results = Vec::with_capacity(ids.len());
    for handle in handles {
        results.push(handle.await.expect("fetch task panicked"));
    }
    results
}

/// `tokio::sync::mpsc`：异步多生产者单消费者 channel，返回所有消息之和。
pub async fn async_channel_sum(producers: usize, per_producer: usize) -> usize {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<usize>(64);
    for p in 0..producers {
        let tx = tx.clone();
        tokio::spawn(async move {
            for i in 0..per_producer {
                if tx.send(p * 100 + i).await.is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let mut sum = 0;
    while let Some(value) = rx.recv().await {
        sum += value;
    }
    sum
}
