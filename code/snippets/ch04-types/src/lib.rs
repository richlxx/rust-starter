//! 第 4 章示例：结构体、枚举、模式匹配与 Trait。
//!
//! ```compile_fail
//! use ch04_types::Book;
//!
//! let book = Book::new("Rust in Action", "Tim McNamara", 456);
//! let title = book.into_title(); // 消耗 book
//! println!("{}", book.title);    // 编译错误：borrow of moved value
//! ```
//!
//! ```compile_fail
//! use ch04_types::LibraryEvent;
//!
//! let event = LibraryEvent::Closed;
//! match event {
//!     LibraryEvent::Closed => {}
//!     // 编译错误：非穷尽匹配，缺少其他变体或通配分支
//! }
//! ```

use std::fmt;

/// 具名结构体：一本馆藏图书。
#[derive(Debug, Clone, PartialEq)]
pub struct Book {
    pub title: String,
    pub author: String,
    pub pages: u32,
}

/// 元组结构体：newtype，用类型区分“页数”与普通整数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pages(pub u32);

/// 单元结构体：不携带数据，常用于标记或实现 trait。
#[derive(Debug, Clone, Copy)]
pub struct ShelfMarker;

impl Book {
    /// 关联函数（没有 `self`），充当构造器；`impl Into<String>` 接受 `&str` 或 `String`。
    pub fn new(title: impl Into<String>, author: impl Into<String>, pages: u32) -> Self {
        Self {
            title: title.into(),
            author: author.into(),
            pages,
        }
    }

    /// `&self`：只读方法，不取得所有权。
    pub fn is_long(&self) -> bool {
        self.pages > 500
    }

    /// `&mut self`：需要修改字段的方法。
    pub fn retitle(&mut self, title: impl Into<String>) {
        self.title = title.into();
    }

    /// `self`：消耗自身，把字段的所有权交还调用者。
    pub fn into_title(self) -> String {
        self.title
    }
}

impl fmt::Display for Book {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "《{}》({}, {} 页)", self.title, self.author, self.pages)
    }
}

/// 枚举 = 代数数据类型：每个变体可以携带不同形状的数据。
#[derive(Debug, Clone, PartialEq)]
pub enum LibraryEvent {
    Added { id: u32, title: String },
    Borrowed { id: u32, by: String },
    Returned(u32),
    Closed,
}

/// 用 `match` 做穷尽模式匹配：新增变体时编译器会强制更新这里。
pub fn describe(event: &LibraryEvent) -> String {
    match event {
        LibraryEvent::Added { id, title } => format!("#{id} 入库：{title}"),
        LibraryEvent::Borrowed { id, by } if by.eq_ignore_ascii_case("admin") => {
            format!("#{id} 由管理员 {by} 借出")
        }
        LibraryEvent::Borrowed { id, by } => format!("#{id} 被 {by} 借走"),
        LibraryEvent::Returned(id) => format!("#{id} 已归还"),
        LibraryEvent::Closed => "今日闭馆".to_string(),
    }
}

/// `Option` + 迭代器：可能找到、也可能找不到。
pub fn find_book<'a>(books: &'a [Book], title: &str) -> Option<&'a Book> {
    books.iter().find(|b| b.title == title)
}

/// `Result` + `let ... else`：找不到时提前返回错误。
pub fn require_book<'a>(books: &'a [Book], title: &str) -> Result<&'a Book, String> {
    let Some(book) = find_book(books, title) else {
        return Err(format!("未找到图书：{title}"));
    };
    Ok(book)
}

/// Trait：共享行为（类似接口或抽象基类）。
pub trait Summary {
    /// 必须实现的方法。
    fn summarize(&self) -> String;

    /// 默认方法：实现者不覆盖时使用。
    fn short_summary(&self) -> String {
        let s = self.summarize();
        let cutoff = s.char_indices().nth(20).map(|(i, _)| i).unwrap_or(s.len());
        if cutoff < s.len() {
            format!("{}…", &s[..cutoff])
        } else {
            s
        }
    }
}

impl Summary for Book {
    fn summarize(&self) -> String {
        format!(
            "{} 写了《{}》，共 {} 页。",
            self.author, self.title, self.pages
        )
    }
}

/// 静态分发：泛型 + trait bound，编译期为每个具体类型生成一份代码（单态化）。
pub fn notify<T: Summary>(item: &T) -> String {
    format!("公告：{}", item.summarize())
}

/// 动态分发：trait 对象，运行期通过虚表调用，同一集合可容纳不同具体类型。
pub fn summarize_all(items: &[&dyn Summary]) -> Vec<String> {
    items.iter().map(|item| item.summarize()).collect()
}

/// 泛型 + trait bound：返回切片中的最大值；空切片返回 `None`。
pub fn largest<T: PartialOrd + Copy>(list: &[T]) -> Option<T> {
    let mut max = *list.first()?;
    for &item in &list[1..] {
        if item > max {
            max = item;
        }
    }
    Some(max)
}
