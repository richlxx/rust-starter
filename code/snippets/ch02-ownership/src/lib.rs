//! 第 2 章示例：类型、变量与所有权。
//!
//! 本模块的文档测试里藏着一批**编译不过**的代码（`compile_fail`）：
//! 它们展示所有权规则如何在编译期阻止错误。运行 `cargo test` 时，
//! rustdoc 会确认这些代码确实无法通过编译。
//!
//! ```compile_fail,E0382
//! let s = String::from("hello");
//! let t = s;          // s 的所有权被移动给 t
//! println!("{s}");    // 编译错误：borrow of moved value: `s`
//! ```
//!
//! ```compile_fail,E0382
//! fn consume(s: String) {}
//!
//! let s = String::from("hello");
//! consume(s);         // 所有权进入函数，函数结束时释放
//! consume(s);         // 编译错误：use of moved value: `s`
//! ```
//!
//! ```compile_fail
//! let s = String::from("hello");
//! let handle = std::thread::spawn(|| println!("{s}")); // 闭包可能比 s 活得久
//! handle.join().unwrap();
//! ```

/// 取得所有权，返回长度；`s` 在函数结束时被释放。
pub fn take_and_len(s: String) -> usize {
    s.len()
}

/// 借用 `&str`，不取得所有权。
pub fn borrowed_len(s: &str) -> usize {
    s.len()
}

/// 返回新字符串：所有权从函数内部移出给调用者。
pub fn make_greeting(name: &str) -> String {
    format!("Hello, {name}!")
}

/// 显式克隆：得到一份独立的副本。
pub fn duplicated(s: &str) -> String {
    s.to_owned()
}

/// 返回第一个单词（没有空格则返回整串）的切片——切片是对原字符串的借用。
pub fn first_word(s: &str) -> &str {
    match s.find(' ') {
        Some(i) => &s[..i],
        None => s,
    }
}

/// 在析构时打印信息的类型：演示 RAII 与 `Drop`。
pub struct NoisyDrop(pub &'static str);

impl Drop for NoisyDrop {
    fn drop(&mut self) {
        println!("[drop] {}", self.0);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn shadowing_can_change_type() {
        let spaces = "   ";
        let spaces = spaces.len();
        assert_eq!(spaces, 3);
    }
}
