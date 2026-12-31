# 第 6 章 模块、并发与异步入门

> **本章目标**
>
> - 掌握 `mod`/`pub`/`use` 与 Cargo workspace 的组织方式
> - 理解线程、`Send`/`Sync` 标记 trait 以及 `Arc<Mutex<T>>`、channel
> - 建立 `async`/`await` 与 Future 的心智模型，跑通第一个 Tokio 程序
> - 清点从 C++ 迁移过来的常见思维惯性

本章对应代码：`code/snippets/ch06-concurrency/`（tag `ch06`）。

---

## 6.1 模块系统

Rust 用模块（module）组织代码、控制可见性，**没有头文件**。

```rust
// src/lib.rs 是 crate 的根模块
mod config;           // 声明子模块，编译器会找 src/config.rs 或 src/config/mod.rs
pub mod handlers;     // pub：对外可见

pub use handlers::health;   // 重导出，调用方可以用 crate::health 访问
```

规则速记：

- **路径**：`crate::` 从当前 crate 根开始；`super::` 上一级模块；`self::` 当前模块。2018 版起 `use` 路径像文件系统一样从 crate 根或外部 crate 名开始。
- **可见性默认私有**：模块里的项默认只对当前模块（及其子模块）可见。`pub` 让父模块看到，但父模块的父模块还需要它是 `pub` 链路上的每一环——直到你看到 `pub(crate)`（crate 内可见）、`pub(super)`（父模块可见）。**Rust 的可见性是“最小暴露”的，这是它 API 边界清晰的原因。**
- **文件布局**：`src/foo.rs` 或 `src/foo/mod.rs` 对应 `mod foo;`。现代风格用 `foo.rs` + 同名 `foo/` 目录放子模块。
- **`lib.rs` 与 `main.rs` 分离**：业务逻辑放 `lib.rs`，`main.rs` 只做装配。这样集成测试、示例、基准、后续的 `bin/` 都能复用 library crate。BookHub 从第 8 章起一直采用这种结构。

### Cargo workspace

第 1 章我们已经在使用 workspace：`code/Cargo.toml` 是所有示例的根，成员共享同一个 `target/` 与 `Cargo.lock`：

```toml
[workspace]
resolver = "3"
members = ["snippets/ch01-hello", "snippets/ch02-ownership", "bookhub"]

[workspace.package]
edition = "2024"
rust-version = "1.85"

[workspace.dependencies]
tokio = { version = "1", features = ["rt-multi-thread", "macros", "sync", "time"] }
```

成员在自己的 `Cargo.toml` 中继承：

```toml
edition.workspace = true
tokio.workspace = true
```

好处：依赖版本统一、编译产物共享、`cargo test --workspace` 一条命令验证全部代码；同时成员之间保持清晰的 crate 边界（`crate::` 边界强制暴露最小 `pub` API）。本书的 BookHub 是一个成员，书中的小示例是其他成员。

> **C++ 对照专栏：头文件 vs 模块**
>
> | C++ | Rust |
> |---|---|
> | `.h` 声明 + `.cpp` 实现，`#include` 文本替换 | 一个 `.rs` 文件就是一个模块，声明与实现在一起 |
> | include guard / `#pragma once` | 不存在，`mod`/`use` 没有重复包含问题 |
> | 命名空间 + `using namespace` | `mod` + 显式 `use`，没有全局命名空间污染 |
> | 链接阶段的重复定义（ODR）与链接顺序 | 不存在，编译器直接按模块图编译 |
> | 静态库/动态库 + 公开头文件 | crate 的 `pub` API |
> | 友元、前向声明、PIMPL 隐藏实现 | 私有字段 + `pub(crate)`，不需要 PIMPL 也能把实现细节留在 crate 内部 |

---

## 6.2 线程与 `Send`/`Sync`

### 6.2.1 创建线程与作用域线程

```rust
use std::thread;

/// thread::scope 允许线程借用局部数据，无需 Arc 或 'static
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
```

`thread::scope` 创建的线程保证在 `scope` 结束前全部 join，因此可以安全借用局部切片；而普通的 `thread::spawn` 要求闭包 `'static`（可能比当前栈帧活得久），借用局部变量时必须 `move` 所有权进去。`scope` 相当于 C++ 的 `std::jthread` 的 RAII join + 可以借用栈上数据。

### 6.2.2 共享状态与 channel

- **`Arc<Mutex<T>>`**：多线程共享并修改数据（第 3 章已见，`mutex_counter`）。
- **`mpsc::channel`**：多生产者单消费者。`ch06-concurrency` 中需要注意 `drop(tx)`：

```rust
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
    drop(tx); // 关闭最后一个发送端，否则 rx 永远等不到“所有发送端关闭”
    rx.iter().count()
}
```

每个生产者拿到 `tx` 的克隆；主线程自己持有的 `tx` 若不 drop，`rx.iter()` 在生产者结束后仍会阻塞，等待一个永远不会到来的消息。**“所有发送端关闭时接收端结束”是 channel 关闭语义的核心**，忘记 drop 是常见的实操错误。

> **提示**：要“广播给多个订阅者”，标准库没有内置的 broadcast channel；Tokio 提供了 `tokio::sync::broadcast`。C++ 里对应的概念是条件变量 + 队列，Rust 中优先考虑 channel，避免手工条件变量。

### 6.2.3 `Send` 与 `Sync`

这是 Rust 并发安全的核心，也是它的独特之处：

- **`Send`**：类型的值可以在线程间**转移所有权**。
- **`Sync`**：类型的引用 `&T` 可以被多个线程**同时共享**（即 `T: Sync` 意味着 `&T: Send`）。

它们是**自动 trait**（auto trait）：编译器根据字段自动推导，不需要手动实现（`unsafe impl` 除外）。绝大多数类型都是 `Send + Sync`；下面是重要的反例：

| 类型 | `Send` | `Sync` | 原因 |
|---|---|---|---|
| `i32`、`String`、`Vec<T>` | ✅ | ✅ | 普通所有权数据 |
| `Box<T>`（`T: Send`） | ✅ | ✅ | 跟随内部类型 |
| `Rc<T>` | ❌ | ❌ | 非原子引用计数，跨线程会破坏计数 |
| `RefCell<T>` | ✅（若 `T: Send`） | ❌ | 非同步的内部可变性 |
| `UnsafeCell<T>` | 取决于用法 | ❌ | 内部可变性的底层原语 |
| 裸指针 `*const T` / `*mut T` | ❌ | ❌ | 编译器不信任裸指针 |
| `Arc<T>`（`T: Send + Sync`） | ✅ | ✅ | 原子计数 |
| `Mutex<T>`（`T: Send`） | ✅ | ✅ | 互斥保证 |
| `tokio::sync::Mutex<T>` | ✅（`T: Send`） | ✅ | 异步互斥 |

`ch06-concurrency` 的文档测试用 `compile_fail` 验证了两种典型错误：

```rust
// 编译错误：`Rc<i32>` cannot be sent between threads safely
let shared = Rc::new(5);
std::thread::spawn(move || println!("{shared}"));

// 编译错误：`RefCell<i32>` cannot be shared between threads safely
let counter = RefCell::new(0);
thread::scope(|scope| {
    scope.spawn(|| *counter.borrow_mut() += 1);
    scope.spawn(|| *counter.borrow_mut() += 1);
});
```

同时，`send_sync_markers()` 在编译期验证 `Arc<Mutex<Vec<u8>>>`、`tokio::sync::Mutex<u64>` 等类型满足 `Send + Sync`。

> **C++ 对照专栏：数据竞争：纪律 vs 类型系统**
>
> - C++ 中，`shared_ptr` 的**引用计数**是原子的，但**被指向的对象**不是；捕获引用 `&` 的 lambda 交给 `std::thread` 可能悬垂；`std::function` 本身不是线程安全的。这些错误只能在运行时（TSan、崩溃、诡异结果）暴露。
> - Rust 中：把 `Rc` 移进线程、把 `RefCell` 跨线程共享、把 `&T` 在没有 `T: Sync` 时发到线程，**全部是编译错误**。
> - 但这不代表 Rust 消灭了所有并发 bug：**死锁、逻辑竞态、顺序依赖**仍然是设计问题。Rust 保证的是“内存安全层面没有数据竞争”，不是“并发程序自动正确”。

---

## 6.3 async/await 与 Tokio 入门

### 6.3.1 为什么需要异步

后端服务的大部分时间在**等 I/O**：等数据库、等下游 API、等 Redis、等磁盘。线程模型下，1 万个并发连接需要 1 万线程（每个线程栈默认若干 MB），上下文切换成本高；异步模型用少量线程运行海量任务，任务在 `await` 处挂起、把线程让给其他任务，I/O 就绪后再恢复。

### 6.3.2 Future 的心智模型

- `async fn` 返回一个实现了 `Future` 的类型；`async` 块同理。
- **Future 是惰性的**：创建 Future 不会执行任何事，直到被 `.await` 或 `tokio::spawn` 驱动（`poll`）。
- `.await` 是**挂起点**：如果 Future 还没就绪，当前任务让出线程；就绪后从这里继续执行。`async fn` 编译后大致是一个状态机，`.await` 处就是状态切换点。
- 异步执行需要**运行时**：Tokio 负责调度任务、驱动 IO、定时器。`#[tokio::main]` 就是把 `async fn main` 包装进运行时并阻塞等待其完成。

```rust
/// 并发“抓取”一批条目：每个任务独立 sleep 后返回，最后按输入顺序汇总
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
```

要点：

- `tokio::spawn` 把一个 Future 变成独立任务并发执行，返回 `JoinHandle<T>`；`handle.await` 等待它完成并取回 `Result<T, JoinError>`。
- `spawn` 的任务必须 `Send + 'static`——它可能被运行时移动到任意工作线程上执行，且生命周期不受当前函数的借用约束。第 9 章会解释为什么这会影响你写 axum handler 的方式。
- `tokio::sync::mpsc` 是异步版 channel，`send().await` / `recv().await` 在通道满/空时挂起而不是阻塞线程。

### 6.3.3 两个最重要的实操规则

1. **不要在 `.await` 期间持有 `std::sync::Mutex` 的 guard**。因为它会阻塞同一线程上的其他任务，甚至导致死锁；跨 `.await` 持锁请用 `tokio::sync::Mutex`，或者缩小锁的作用域，让 guard 在 `.await` 之前释放。
2. **不要在异步运行时里执行阻塞操作**（同步文件 IO、同步 DNS、CPU 密集计算、密码哈希）。用 `tokio::task::spawn_blocking` 把它交给阻塞线程池；第 9 章会专门讲。

### 6.3.4 与 C++ 的对照

- 异步模型上，Tokio 的 `async/await` 与 C++20 协程的思想相近（状态机 + 调度器），但 Rust 把 Future 写进了语言与标准库 trait，生态围绕它形成了统一的运行时与库接口（`Future` 是 trait，Tokio 是运行时实现）。C++20 协程没有统一的执行器与 `Future` 类型，需要自选 cppcoro/libunifex 等库或手写。
- Tokio 的 `spawn` ≈ 协程的初始挂起 + 交给线程池调度；`JoinHandle` ≈ `std::future` + 结果取回。不同的是 Rust 的 Future 是**按引用借用检查过的**，跨 `spawn` 必须 `Send + 'static`，这避免了很多 C++ 协程里“协程在挂起期间引用了已销毁对象”的事故。

---

## 6.4 从 C++ 迁移的思维惯性清单

这部分是经验总结，建议在写第一个 BookHub 模块之前读一遍，以后遇到编译错误时回来对照：

1. **不要条件反射地 `.clone()`**。先问“谁拥有它”；能借用就借用。到处 clone 会让代码又慢又难改。
2. **型式化的共享状态优先用索引或“所有权明确”的结构**，而不是 `Rc<RefCell<Vec<Node>>>` 这种指针 spaghetti。后端代码中直接用 `Arc<Mutex<...>>` 的情况也很少——数据库才是共享状态的归宿。
3. **参数优先用 `&str` / `&[T]`，不要 `&String` / `&Vec<T>`**。前者更通用，调用方不用多写一层借用。
4. **`&self` 方法返回 `&str` 或 `&[T]` 时要检查生命周期**，多数时候省略规则能处理；处理不了时先想“该不该返回所有权”。
5. **不要用 `new` 命名构造器**：Rust 社区惯例是 `Type::new(...)` 或语义化名字（`Book::with_pages(...)`），没有 `box`/`new` 关键字的成员构造。构造函数不能失败时返回 `Self`，可能失败时返回 `Result<Self, E>`。
6. **别把 `as` 当 `static_cast` 用**。`as` 只做数值截断/符号扩展与裸指针转换，是有损的；有损转换要显式用 `TryFrom`/`try_into`，无损用 `From`/`into`。
7. **用 clippy 当免费 code review**：`cargo clippy -- -D warnings` 能抓到很多惯用法问题（无用的 clone、可简化的 match、`&String` 参数等）。
8. **生产代码里 `unwrap` 是气味**：要么证明它不可能失败（`expect("why")` 写明理由），要么改为 `?`。
9. **枚举比布尔参数好**：`fn set(visible: bool)` 不如 `enum Visibility { Public, Private }`，可读、可扩展、不会传反。
10. **错误类型要设计**：不要到处 `Result<T, Box<dyn Error>>`；用 `thiserror` 为领域定义枚举错误，在边界统一转换。

---

## 6.5 小结与练习

**小结**

- 模块与 `pub` 构成 crate 的 API 边界；workspace 统一管理多个 crate 的依赖与构建。
- `Send`/`Sync` 让数据竞争在编译期被发现；`Rc`/`RefCell` 不可跨线程；`Arc<Mutex<T>>` 是共享可变状态的默认组合。
- Future 是惰性的状态机；`async/await` 需要 Tokio 这样的运行时驱动；`spawn` 的任务必须 `Send + 'static`。
- 异步代码两条铁律：不跨 `await` 持同步锁、阻塞操作交给 `spawn_blocking`。

**练习**

1. 写一个并发程序：用 `thread::scope` 并发计算 1..=1_000_000 的和（分 4 段），再用 `#[tokio::test]` 写一个异步版本（用 `tokio::spawn` 或 `join!`），比较两者代码结构。
2. 给 `ch06-concurrency` 写一个 `compile_fail` 文档测试，证明 `std::sync::MutexGuard` 不能被发送到另一个线程（提示：把 guard 移进 `thread::spawn`）。
3. 思考题：为什么 `tokio::spawn` 的任务要求 `'static`？如果去掉这个约束，可能出现什么问题？试着举一个借用局部变量导致悬垂的例子。

第一部分到此结束。你现在已经具备了阅读和编写 axum 后端代码所需的 Rust 基础。下一章开始，我们正式进入 Axum 的世界。
