//! 第 3 章示例：借用、生命周期与智能指针。
//!
//! ## 借用检查器拦下的代码（`compile_fail`）
//!
//! ```compile_fail,E0502
//! let mut data = vec![1, 2, 3];
//! let first = &data[0];   // 不可变借用
//! data.push(4);           // 编译错误：已有不可变借用时不能可变借用
//! println!("{first}");
//! ```
//!
//! ```compile_fail,E0499
//! let mut data = vec![1, 2, 3];
//! let a = &mut data;
//! let b = &mut data;      // 编译错误：同一作用域只能有一个可变借用
//! a.push(4);
//! b.push(5);
//! ```
//!
//! ```compile_fail
//! fn dangling() -> &String {
//!     let s = String::from("never returned");
//!     &s
//! } // 编译错误：缺少生命周期标注，且不能返回局部变量的引用
//! ```
//!
//! ```compile_fail,E0597
//! let outer;
//! {
//!     let inner = String::from("inner");
//!     outer = &inner;     // 编译错误：`inner` does not live long enough
//! }
//! println!("{outer}");
//! ```

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

/// 接收两个字符串切片，返回较长者——两个入参与返回值共享同一个生命周期 `'a`。
pub fn longest<'a>(x: &'a str, y: &'a str) -> &'a str {
    if x.len() >= y.len() { x } else { y }
}

/// 只保存原字符串第一句话的“摘录”：结构体持有引用，因此必须标注生命周期。
pub struct Excerpt<'a> {
    pub part: &'a str,
}

impl<'a> Excerpt<'a> {
    pub fn new(text: &'a str) -> Self {
        let end = text.find('.').map(|i| i + 1).unwrap_or(text.len());
        Self { part: &text[..end] }
    }
}

impl fmt::Display for Excerpt<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.part)
    }
}

/// Box：把值放到堆上，拥有唯一所有权（类比 C++ 的 `std::unique_ptr`）。
pub fn boxed_len(s: &str) -> usize {
    let boxed: Box<String> = Box::new(s.to_owned());
    boxed.len()
}

/// Rc：单线程引用计数共享（类比非线程安全的 `std::shared_ptr`）。返回两个 Rc 指向的向量元素之和。
pub fn rc_shared_sum() -> i32 {
    let shared = Rc::new(vec![1, 2, 3]);
    let second = Rc::clone(&shared);
    assert_eq!(Rc::strong_count(&shared), 2);
    second.iter().sum()
}

/// RefCell：把借用检查从编译期推迟到运行期，用于“通过共享绑定获得可变借用”。
pub fn refcell_demo() -> Vec<i32> {
    let cell = RefCell::new(vec![1, 2]);
    cell.borrow_mut().push(3); // 运行时可变借用，语句结束即归还
    cell.borrow().clone() // 运行时不可变借用
}

/// Weak：不增加强引用计数；所有者仍存活时 `upgrade` 可以得到临时 Rc。
/// 返回 (升级前的强引用计数, 弱引用计数, 升级后的强引用计数)。
pub fn weak_reference_counts() -> (usize, usize, usize) {
    let owner = Rc::new(String::from("shared"));
    let weak = Rc::downgrade(&owner);
    let (strong_before, weak_count) = (Rc::strong_count(&owner), Rc::weak_count(&owner));
    let upgraded = weak.upgrade().expect("owner is still alive");
    let strong_during = Rc::strong_count(&owner);
    drop(upgraded);
    (strong_before, weak_count, strong_during)
}

/// Arc<Mutex<T>>：跨线程共享并修改数据（线程安全版的 `Rc<RefCell<T>>`）。
pub fn parallel_counter(threads: usize, increments_per_thread: usize) -> usize {
    let counter = Arc::new(Mutex::new(0usize));
    let mut handles = Vec::with_capacity(threads);
    for _ in 0..threads {
        let counter = Arc::clone(&counter);
        handles.push(std::thread::spawn(move || {
            for _ in 0..increments_per_thread {
                let mut guard = counter.lock().expect("mutex poisoned");
                *guard += 1;
            } // guard 在此释放，锁归还
        }));
    }
    for handle in handles {
        handle.join().expect("worker panicked");
    }
    *counter.lock().expect("mutex poisoned")
}
