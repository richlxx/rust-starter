# 第 9 章 异步 Rust 与 Tokio 实战

> **本章目标**
>
> - 理解 Future 的惰性、`.await` 与 Tokio 运行时的关系
> - 掌握 `spawn`、`join!`、`select!`、超时、取消与 `Semaphore` 并发控制
> - 划清阻塞代码与异步代码的边界，会用 `spawn_blocking`
> - 分清 `tokio::sync` 与 `std::sync` 的同步原语，避开跨 `await` 持锁的坑
> - 为 BookHub 实现优雅关闭

本章对应代码：`code/snippets/ch09-async/` 与 `code/bookhub/src/main.rs`（tag `ch09`）。

---

## 9.1 Future 到底是什么

第 6 章建立了初步直觉：`async fn` 返回 Future，Future 是惰性的状态机。现在把它讲透一点。

`async fn foo() -> T` 被编译器改写成返回一个实现了 `Future<Output = T>` 的匿名类型。`Future` trait 的核心只有一个方法：

```rust
pub trait Future {
    type Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output>;
}
```

- `poll` 被调用时，Future 尝试向前推进：能完成就返回 `Poll::Ready(value)`；还不能完成（比如在等网络数据）就注册一个 `Waker` 并返回 `Poll::Pending`。
- 每个 `.await` 对应状态机的一个挂起点：运行时会保存当前状态，把线程还给其他任务；I/O 就绪后 `Waker` 唤醒任务，运行时再次 `poll` 它。
- **没人 poll，Future 就什么也不做**。这正是“Future 是惰性的”的含义：

```rust
let fut = async { println!("这行不会执行"); };
// 没有 .await、没有 spawn，fut 只是被创建，什么也没发生
```

- `tokio::spawn(fut)` 把 Future 交给运行时，变成独立任务；`.await` 则是在当前任务内等待另一个 Future。
- `Pin` 的作用是保证 Future 在内存中不会被移动（自引用状态机需要稳定地址）。日常业务代码几乎不需要直接碰 `Pin`；`tokio::select!`、`tokio::spawn`、Box::pin 会处理它。

---

## 9.2 任务、并发组合与取消

### `join!`：并发等待多个 Future

```rust
let start = Instant::now();
tokio::join!(
    tokio::time::sleep(Duration::from_millis(50)),
    tokio::time::sleep(Duration::from_millis(50)),
    tokio::time::sleep(Duration::from_millis(50)),
);
println!("三个 50ms sleep 并发执行总耗时约 {:?}", start.elapsed());
```

`join!` 在**当前任务**内并发轮询多个 Future，等全部完成。总耗时约 50ms 而不是 150ms。失败传播用 `try_join!`。

### `spawn`：独立任务

```rust
let handle = tokio::spawn(async move {
    tokio::time::sleep(Duration::from_millis(10)).await;
    42
});
let value = handle.await.expect("task panicked"); // JoinError 表示任务 panic 或被取消
```

`spawn` 的任务在运行时中独立调度，要求 `Send + 'static`。`JoinHandle::abort()` 可以取消任务；任务在下一个 `.await` 挂起点被丢弃。`JoinError` 有两种情况：任务 panic（`is_panic`）或任务被取消（`is_cancelled`）。

### `select!`：谁先完成用谁

```rust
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
```

`select!` 并发轮询多个分支，第一个完成的胜出，其余分支被取消（丢弃对应的 Future）。经典用途：请求与超时/关闭信号赛跑、合并多个 channel、带优先级的等待。

注意：被 `select!` 取消的 Future 会在挂起点被直接丢弃，**取消安全性（cancel safety）**是指“在任意 `.await` 处被取消不会丢数据或破坏状态”。标准库与 Tokio 的 `recv()`、`sleep()`、`TcpStream` 读写等通常是取消安全的；而像“读一半的缓冲区再 await 另一个操作”这种自定义逻辑就需要小心。用 `tokio::sync::mpsc::Receiver::recv()` 时，取消是安全的；用 `select!` 配合有状态的自定义 Future 时要查文档。

### 超时

`tokio::time::timeout(duration, future)` 返回 `Result<T, Elapsed>`：

```rust
pub async fn with_timeout<F, T>(duration: Duration, future: F) -> Option<T>
where
    F: std::future::Future<Output = T>,
{
    tokio::time::timeout(duration, future).await.ok()
}
```

超时发生时，传入的 Future 被丢弃（取消）。这就是为什么**任何在 await 期间可能被取消的异步操作，都不应该留下半截状态**——如上面的取消安全性。

### `Semaphore`：限制并发度

```rust
pub async fn parallel_squares(jobs: &[u32], limit: usize) -> Vec<u32> {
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
```

`Semaphore` 持有许可（permit）才能继续，许可在 `_permit` 离开作用域时归还。这是“限流/控制对下游并发”的基础工具。异步单飞（single-flight）、连接池内部也都用到类似思路。

---

## 9.3 阻塞与异步的边界

异步运行时的工作线程数量有限（默认等于 CPU 核数），每个任务都应该**快速让出**。以下操作会**阻塞线程**，绝不能在 async 任务里直接执行：

- 同步网络 IO（`std::net`、`reqwest::blocking`）
- 同步文件 IO（`std::fs`）
- CPU 密集计算（大循环、压缩、哈希、图像处理）
- 密码哈希（Argon2/bcrypt——第 13 章注册登录会处理）
- 标准库 `Mutex` 长时间持锁、`thread::sleep`

解决方式：`tokio::task::spawn_blocking` 把闭包交给专门的阻塞线程池（默认上限 512 个线程，可配置）：

```rust
pub async fn hash_in_blocking(input: String) -> u64 {
    tokio::task::spawn_blocking(move || cpu_heavy(&input))
        .await
        .expect("blocking task panicked")
}
```

- 闭包必须 `'static + Send`，返回类型 `Send`。
- 花一点时间在“这到底算 IO 还是 CPU”的区分上：网络与数据库是 IO（有异步 API）；哈希、压缩、解析大 JSON 是 CPU（`spawn_blocking` 或 `rayon`）。
- 如果整个程序是 CPU 密集、没有多少 IO，其实不需要异步运行时；Tokio 的优势在 IO 密集型服务。

> **注意**：`tokio::time::sleep` 会挂起任务（不阻塞线程）；`std::thread::sleep` 会阻塞整个工作线程——两者名字像，行为完全不同。

---

## 9.4 `std::sync` 还是 `tokio::sync`

第 3 章和本章的文档测试展示了一个重要规则：

```rust
use std::sync::Mutex;

async fn hold_guard() {
    let mutex = Mutex::new(0);
    let mut guard = mutex.lock().unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    *guard += 1;
}

fn require_send<T: Send>(_: T) {}
fn main() {
    require_send(hold_guard()); // 编译错误：future cannot be sent between threads safely
}
```

`std::sync::MutexGuard` 是 `!Send` 的。跨 `.await` 持有它，会让整个 Future 变成 `!Send`——`tokio::spawn` 要求 `Send`，所以编译直接失败。即便在单个 `#[tokio::main]` 里不 spawn，编译器也会报错提醒你，因为 Tokio 的任务随时可能被调度到别的线程。

两种锁的适用场景：

| | `std::sync::Mutex` | `tokio::sync::Mutex` |
|---|---|---|
| 获取方式 | 同步 `lock()`，可能阻塞线程 | `lock().await`，挂起任务不阻塞线程 |
| 适用场景 | 锁内**没有** `.await`，临界区极短（如读内存计数） | 锁内**必须**有 `.await`（例如持锁写数据库） |
| 性能 | 更轻量 | 有异步开销，略慢 |
| 跨 await 持有 | 编译失败（!Send） | 可以 |

**默认优先 `std::sync::Mutex`，并且不要在 `.await` 期间持有它**；确实需要跨 await 持锁（例如“读出-检查-写回”必须原子化）时再换 `tokio::sync::Mutex`，同时要意识到持锁期间其他任务都在排队，临界区应该尽量短。

Tokio 还提供：`tokio::sync::RwLock`、`mpsc`（多生产者单消费者）、`oneshot`（单次发送）、`broadcast`（广播，第 18 章可能用到）、`watch`（只保留最新值的广播）、`Notify`（事件通知）。

---

## 9.5 优雅关闭

生产服务不能随时被“一刀切”。容器编排平台发 SIGTERM 后，通常给 10~30 秒的宽限期：服务应该**停止接受新连接、把进行中的请求处理完、释放资源（关闭连接池）、再退出**。axum 内置了支持：

`code/bookhub/src/main.rs`（本章改动）：

```rust
use bookhub::build_router;
use tokio::signal;

#[tokio::main]
async fn main() {
    let addr = "127.0.0.1:3000";
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| panic!("无法监听 {addr}: {e}"));
    println!("BookHub 已启动：http://{addr}/health/live");

    axum::serve(listener, build_router())
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("服务器异常退出");
    println!("BookHub 已优雅退出");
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
    println!("收到关闭信号，开始优雅关闭（等待进行中的请求完成）…");
}
```

- `with_graceful_shutdown(fut)`：当 `fut` 完成时，服务器停止接受新连接，等待所有正在处理的连接结束后返回。
- 用 `tokio::select!` 同时监听 Ctrl+C 与 SIGTERM；`#[cfg(not(unix))]` 分支保证跨平台编译。
- 第 23 章的后台任务也会接收同一个关闭信号（用 `CancellationToken` 或 `watch` channel 通知所有任务退出），确保任务不会在写入一半时被强杀。

手动验证：`cargo run -p bookhub`，按 `Ctrl+C`，应看到启动信息、关闭信号提示，以及最后的“已优雅退出”。

---

## 9.6 常见陷阱清单

1. **在 async 中执行阻塞操作**——最隐蔽的性能杀手：一个同步 `std::thread::sleep` 会卡住整个工作线程上的所有任务。用 `spawn_blocking` 或异步 API。
2. **跨 `.await` 持有 `std::sync::Mutex` guard**——编译器会拦住（好），但如果用 `tokio::sync::Mutex` 又长时间持锁，会变成吞吐瓶颈。
3. **`select!` 丢弃 Future 时数据丢失**——`select!` 会取消未完成的分支。写操作要么具备取消安全性（能安全地在任意 await 点被丢弃），要么在独立任务里执行（`spawn` 后 select 它的 JoinHandle 不会取消任务本身，需要显式 abort）。
4. **`spawn` 里忘掉错误检查**——`JoinHandle` 返回 `Result`，不 `.await`/不处理的话 panic 会被静默吞掉；后台任务里需要显式记录错误（第 18 章）。
5. **`spawn` 的任务持有 `Arc` 导致资源不释放**——长生命周期任务要能响应关闭信号，否则优雅关闭会卡住。
6. **`tokio::time::sleep(Duration::ZERO)`** 反复 yield 造成忙等；需要让出请用 `tokio::task::yield_now().await`。

---

## 9.7 小结与练习

**小结**

- Future 是惰性状态机；`.await` 在当前任务内等待，`spawn` 创建独立任务（`Send + 'static`）。
- `join!` 并发等待、`select!` 取最先完成、`timeout` 加超时、`Semaphore` 限并发；被丢弃的 Future 即被取消。
- 阻塞代码（CPU、同步 IO、密码哈希）放 `spawn_blocking`；默认用 `std::sync::Mutex` 且不跨 await 持锁，必要时用 `tokio::sync::Mutex`。
- `with_graceful_shutdown` + 信号处理实现优雅关闭；后台任务也要响应关闭信号。

**练习**

1. 在 `ch09-async` 中实现 `pub async fn retry_with_timeout<F, Fut, T>(attempts: usize, per_attempt: Duration, op: F) -> Option<T>`：每次调用 `op()` 并加单次超时，失败/超时则重试，全部失败返回 `None`（`F: Fn() -> Fut`、`Fut: Future<Output = Result<T, ()>>`）。写测试覆盖“第一次失败、第二次成功”与“全部超时”。
2. 写一个 `compile_fail` 文档测试，证明 `std::sync::RwLockReadGuard` 跨 `.await` 也会导致 Future 不是 `Send`。
3. 给 BookHub 的 `shutdown_signal` 加一个可配置的“宽限超时”：如果优雅关闭 10 秒内没完成就强制退出（提示：在 `axum::serve(...).with_graceful_shutdown(...)` 外面套一个 `tokio::select!` + `tokio::time::sleep`）。思考：强制退出会中断什么？

下一章我们学习 Tower 与中间件，并用它给 BookHub 装配完整的请求处理层。
