//! # ch01-hello
//!
//! 第 1 章的示例库：演示 package、library crate、模块与测试之间的关系。
//! 可执行入口在 `src/main.rs`，它通过 `use ch01_hello::greet` 复用本包中的函数。
//!
//! 运行测试：
//!
//! ```text
//! cargo test -p ch01-hello
//! ```

/// 生成一句问候语；空白输入会回退为问候“世界”。
///
/// # Examples
///
/// ```
/// assert_eq!(ch01_hello::greet("Rust"), "你好，Rust！");
/// assert_eq!(ch01_hello::greet("  "), "你好，世界！");
/// ```
pub fn greet(name: &str) -> String {
    let name = name.trim();
    let who = if name.is_empty() { "世界" } else { name };
    format!("你好，{who}！")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greets_by_name() {
        assert_eq!(greet("Rust"), "你好，Rust！");
    }

    #[test]
    fn trims_surrounding_whitespace() {
        assert_eq!(greet("  C++  "), "你好，C++！");
    }

    #[test]
    fn falls_back_to_world_for_blank_input() {
        assert_eq!(greet("   "), "你好，世界！");
    }
}
