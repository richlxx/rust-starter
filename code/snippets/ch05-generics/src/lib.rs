//! 第 5 章示例：泛型、闭包、迭代器与错误处理。

use std::collections::HashMap;
use thiserror::Error;

/// 泛型结构体：一个分页结果（后面的数据库与 API 章节会反复出现类似设计）。
#[derive(Debug, Clone, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: u64,
}

impl<T> Page<T> {
    pub fn new(items: Vec<T>, total: u64) -> Self {
        Self { items, total }
    }

    /// 对每个元素做映射，返回新的 `Page<U>`——`FnMut` 允许闭包带内部状态。
    pub fn map<U, F>(self, f: F) -> Page<U>
    where
        F: FnMut(T) -> U,
    {
        Page {
            items: self.items.into_iter().map(f).collect(),
            total: self.total,
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// 泛型函数 + 闭包参数：`Fn` 表示闭包不修改捕获的环境，可以被调用任意多次。
pub fn apply_twice<F>(f: F, x: i32) -> i32
where
    F: Fn(i32) -> i32,
{
    f(f(x))
}

/// 返回一个带内部状态的闭包：`FnMut` 每次调用都会修改捕获的 `current`。
/// `move` 把 `current` 的所有权移入闭包；`impl FnMut() -> i32` 表示“返回某个实现了该 trait 的闭包类型”。
pub fn make_counter(start: i32) -> impl FnMut() -> i32 {
    let mut current = start;
    move || {
        let value = current;
        current += 1;
        value
    }
}

/// 迭代器链 + 闭包：统计文本中词频最高的 n 个单词（忽略大小写与标点）。
/// 频率降序，频率相同按字典序升序。
pub fn top_words(text: &str, n: usize) -> Vec<(String, usize)> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
    {
        *counts.entry(word).or_insert(0) += 1;
    }
    let mut ranked: Vec<(String, usize)> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(n);
    ranked
}

/// 自定义错误类型：`thiserror` 根据注解自动实现 `Display` 与 `std::error::Error`。
#[derive(Debug, Error, PartialEq)]
pub enum ScoreError {
    #[error("`{input}` 不是合法整数")]
    NotANumber { input: String },
    #[error("分数 {0} 超出范围 0..=100")]
    OutOfRange(i32),
}

/// 用 `?` 传播错误：遇到 `Err` 立即返回，遇到 `Ok` 取出值继续。
pub fn parse_score(input: &str) -> Result<u8, ScoreError> {
    let value: i32 = input.trim().parse().map_err(|_| ScoreError::NotANumber {
        input: input.to_owned(),
    })?;
    match u8::try_from(value) {
        Ok(v) if v <= 100 => Ok(v),
        _ => Err(ScoreError::OutOfRange(value)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_is_empty_when_no_items() {
        let page: Page<String> = Page::new(Vec::new(), 0);
        assert!(page.is_empty());
        assert_eq!(page.len(), 0);
    }
}
