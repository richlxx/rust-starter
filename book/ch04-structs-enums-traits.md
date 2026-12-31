# 第 4 章 结构体、枚举、模式匹配与 Trait

> **本章目标**
>
> - 掌握结构体三种形式、方法与关联函数、newtype
> - 理解枚举作为代数数据类型，以及 `Option`/`Result` 的本质
> - 熟练使用 `match`、`if let`、`let else` 与穷尽性检查
> - 理解 trait 作为接口：默认方法、静态分发与动态分发、常用标准 trait

本章对应代码：`code/snippets/ch04-types/`（tag `ch04`）。

---

## 4.1 结构体

Rust 有三种结构体：

```rust
// 具名结构体
#[derive(Debug, Clone, PartialEq)]
pub struct Book {
    pub title: String,
    pub author: String,
    pub pages: u32,
}

// 元组结构体（newtype 常用）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pages(pub u32);

// 单元结构体：不携带数据，常用于标记或实现 trait
#[derive(Debug, Clone, Copy)]
pub struct ShelfMarker;
```

几点说明：

- **Rust 没有 class，也没有继承**。数据用 struct，行为用 `impl` 与 trait，复用靠组合，不靠继承（第 29 章会讨论为什么这在后端设计里反而是优点）。
- 字段默认私有，`pub` 才能被其他模块访问；构造时可用“字段初始化简写”：`Self { title, author, pages }`。
- `#[derive(...)]` 为类型自动实现常见 trait：`Debug`（`{:?}` 打印）、`Clone`、`Copy`、`PartialEq`/`Eq`、`PartialOrd`/`Ord`、`Hash`、`Default` 等。这相当于 C++ 手写 `operator==`/拷贝构造，但一行搞定。
- **newtype 模式**：`Pages(u32)` 是一个独立类型，不能和 `u32` 混用或隐式转换。它有两个价值：让签名自解释（`fn set_pages(p: Pages)` 而不是裸 `u32`），以及绕过孤儿规则为外部类型实现 trait（第 20 章的 ID 类型会反复用到）。
- 结构体的内存布局不保证与字段声明顺序一致（编译器可以重排以减小 padding）；与 C 互操作时需要 `#[repr(C)]`。

---

## 4.2 impl、方法与关联函数

```rust
impl Book {
    /// 关联函数（没有 self），充当构造器
    pub fn new(title: impl Into<String>, author: impl Into<String>, pages: u32) -> Self {
        Self { title: title.into(), author: author.into(), pages }
    }

    /// &self：只读方法
    pub fn is_long(&self) -> bool {
        self.pages > 500
    }

    /// &mut self：需要修改字段
    pub fn retitle(&mut self, title: impl Into<String>) {
        self.title = title.into();
    }

    /// self：消耗自身，把字段所有权交还调用者
    pub fn into_title(self) -> String {
        self.title
    }
}
```

- `impl` 块把方法与类型关联起来；同一个类型可以有多个 `impl` 块。
- 方法第一个参数总是 `self` 的某种形式：`self`（消耗）、`&self`（只读借用）、`&mut self`（可变借用）。没有 `self` 的是关联函数（如 `Book::new`），通过 `Type::func()` 调用。
- **自动引用与解引用**：调用 `book.is_long()` 时，编译器自动取引用（`(&book).is_long()`）；你不需要像 C++ 那样区分 `.` 与 `->`。
- `impl Into<String>` 是“接受任何能转换成 `String` 的类型”，所以 `Book::new("Rust", "Steve", 560)` 和传 `String` 都能编译——这是 Rust 的 `impl Trait` 参数语法，相当于一个匿名泛型参数。
- `into_title(self)` 消耗 `self`，调用后原变量失效（在代码文档的 `compile_fail` 测试中可以看到报错）。

> **C++ 对照专栏**
>
> - Rust 的 `impl` 可以写在任意同 crate 的文件里，不必紧贴类型定义，也没有“类内声明、类外定义”的区分。
> - C++ 的 `const` 成员函数 ≈ Rust 的 `&self` 方法；非 const ≈ `&mut self`。但 Rust 是由方法接收者类型决定借用方式，没有 `mutable` 字段这种口子（需要就用 `Cell`/`RefCell` 显式表达）。
> - C++ 的构造函数/拷贝构造/赋值运算符在 Rust 中由关联函数 + `Clone`/`From`/`Copy` trait 替代；Rust 没有隐式构造与隐式转换。

---

## 4.3 枚举：代数数据类型

Rust 的 `enum` 与 C/C++ 的枚举完全不同——它是一个**和类型（sum type）**，每个变体可以携带不同形状的数据：

```rust
#[derive(Debug, Clone, PartialEq)]
pub enum LibraryEvent {
    Added { id: u32, title: String },
    Borrowed { id: u32, by: String },
    Returned(u32),
    Closed,
}
```

它描述的是一组互斥的可能性：一个事件要么是入库（带 id 和书名），要么是借出（带 id 和借阅人），要么是归还（带 id），要么是闭馆。把“操作类型 + 各自的数据”放在同一个类型里，编译器就能检查你是否处理了所有情况，以及数据访问是否正确。

### Option 与 Result 就是标准库里的枚举

```rust
pub enum Option<T> {
    Some(T),
    None,
}

pub enum Result<T, E> {
    Ok(T),
    Err(E),
}
```

这就是为什么 Rust 没有 `null`（用 `Option<T>`），也没有异常（用 `Result<T, E>`）——空值检查和错误处理都被纳入类型系统，再由 `match`/`?` 处理。`Book::into_title` 的文档测试里可以看到，未覆盖全部变体的 `match` 会编译失败（非穷尽匹配）。

函数返回 `Option` 不代表“失败”，只代表“可能没有值”，适合查找类操作：

```rust
pub fn find_book<'a>(books: &'a [Book], title: &str) -> Option<&'a Book> {
    books.iter().find(|b| b.title == title)
}
```

返回 `Result` 则表示“可能失败，且失败带有原因”：

```rust
pub fn require_book<'a>(books: &'a [Book], title: &str) -> Result<&'a Book, String> {
    let Some(book) = find_book(books, title) else {
        return Err(format!("未找到图书：{title}"));
    };
    Ok(book)
}
```

### 与 C++ 的对照

| 需求 | C++ 写法 | Rust 写法 | 本质差异 |
|---|---|---|---|
| 带标签的联合数据 | `std::variant<A, B>` + `std::visit` | `enum` + `match` | Rust 的 match 强制穷尽，解构类型安全 |
| 可空值 | `std::optional<T>`（或指针/null） | `Option<T>` | 同样类型安全；`Option<&T>` 无需额外开销 |
| 错误 | 异常 / 错误码 / `expected` | `Result<T, E>` | 错误在类型签名里，必须处理 |
| 多态 | 虚函数 + 继承 | trait + `dyn` 或泛型 | 组合优于继承，分派方式可选 |
| 状态机 | `switch` + 手工确保字段有效 | `enum` 变体携带各自数据 | 非法状态不可构造 |

第 16 章的借阅状态机、第 20 章的错误枚举都会大量用到这种“用枚举刻画状态”的设计。

---

## 4.4 模式匹配

`match` 是 Rust 控制流的核心，它不只是 `switch`，而是**检查结构 + 绑定变量 + 穷尽检查**的组合：

```rust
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
```

模式里能做的事情：

- **解构**：`{ id, title }` 直接取出枚举变体里的字段；`Returned(id)` 取出元组字段。
- **守卫（guard）**：`if by.eq_ignore_ascii_case("admin")` 在匹配形状之后再附加条件，不满足则继续尝试后续分支。
- **字面量、范围、通配**：`0..=100`、`_`、`Some(0)`。
- **或模式**：`LibraryEvent::Closed | LibraryEvent::Returned(_) => ...`。
- **`@` 绑定**：`n @ 1..=5 => ...` 既把值绑定到 `n` 又检查范围。

**穷尽性是编译期保证的**：如果你给 `LibraryEvent` 增加一个 `Renewed { id, days }` 变体，所有未覆盖它的 `match` 都会编译失败，直到你处理它。这与 C++ 的 `switch` 加 `default` 形成鲜明对比：业务新增状态时，编译器会主动带你找出所有需要更新的地方。

其他模式匹配语法：

```rust
// if let：只关心一种情况
if let Some(book) = find_book(&books, "Rust in Action") {
    println!("found: {}", book.title);
}

// let else：匹配失败就提前返回，让主流程保持平铺
let Some(book) = find_book(&books, "Rust in Action") else {
    return Err("not found".to_string());
};

// while let：循环解构
while let Some(event) = queue.pop() {
    println!("{}", describe(&event));
}
```

---

## 4.5 Trait：共享行为

### 4.5.1 定义与实现

trait 定义一组类型需要提供的行为，类似接口：

```rust
pub trait Summary {
    /// 必须实现的方法
    fn summarize(&self) -> String;

    /// 默认方法：不覆盖时使用
    fn short_summary(&self) -> String {
        let s = self.summarize();
        let cutoff = s.char_indices().nth(20).map(|(i, _)| i).unwrap_or(s.len());
        if cutoff < s.len() { format!("{}…", &s[..cutoff]) } else { s }
    }
}

impl Summary for Book {
    fn summarize(&self) -> String {
        format!("{} 写了《{}》，共 {} 页。", self.author, self.title, self.pages)
    }
}
```

- trait 方法可以有默认实现，实现者只写必须的方法（类似带默认实现的接口/抽象基类）。默认方法可以调用必须方法，但不能访问实现者的字段（trait 不知道具体类型）。
- trait 可以为已有类型实现，只要 trait 或类型至少有一个在当前 crate（孤儿规则），这保证了不会出现“两个库给同一个类型各写一套 trait”的冲突。
- 运算符重载在 Rust 里就是实现标准 trait：`+` 对应 `Add`，`==` 对应 `PartialEq`，`Display` 对应 `{}` 格式化，`From`/`Into` 对应类型转换。

### 4.5.2 静态分发与动态分发

```rust
/// 静态分发：泛型 + trait bound，编译期为每个具体类型生成一份代码（单态化）
pub fn notify<T: Summary>(item: &T) -> String {
    format!("公告：{}", item.summarize())
}

/// 动态分发：trait 对象，运行期通过虚表调用
pub fn summarize_all(items: &[&dyn Summary]) -> Vec<String> {
    items.iter().map(|item| item.summarize()).collect()
}
```

| | 静态分发（泛型 / `impl Trait`） | 动态分发（`dyn Trait`） |
|---|---|---|
| 分派时机 | 编译期单态化 | 运行期虚表（vtable） |
| 性能 | 可内联，零开销 | 类似虚函数调用 |
| 二进制体积 | 每个具体类型生成一份 | 一份代码 |
| 异质集合 | 不行，一个容器只能放一种具体类型 | 可以，`Vec<Box<dyn Trait>>` |
| 对象安全 | 不涉及 | 方法不能有泛型参数、不能返回 `Self` 等 |

选择原则：**默认用泛型/静态分发，需要存放不同类型或减少单态化膨胀时再用 `dyn`**。axum 的 Handler、Tower 的 Layer 都是基于泛型的静态分发；而你可能需要运行时选择不同实现（如不同的存储后端、通知渠道）时，`dyn` 更合适。

### 4.5.3 常用标准 trait

| trait | 作用 | derive 可用 |
|---|---|---|
| `Debug` | `{:?}` 开发者调试输出 | ✅ |
| `Display` | `{}` 面向用户的输出 | ❌ 手写 |
| `Clone` / `Copy` | 显式克隆 / 隐式按位复制 | ✅ |
| `PartialEq` / `Eq` | 相等比较 | ✅ |
| `PartialOrd` / `Ord` | 排序比较 | ✅ |
| `Default` | 默认值 `Default::default()` | ✅ |
| `Hash` | 作为 `HashMap` 键 | ✅ |
| `From<T>` / `Into<T>` | 无损类型转换 | ❌ 手写 |
| `Iterator` | `for` 循环与迭代器链 | ❌ 手写 |
| `Drop` | 析构 | ❌ 手写 |

`Display` 与 `Debug` 的区别值得牢记：`Debug` 用于调试日志，可以派生；`Display` 用于面向用户的输出，必须手写。第 20 章设计错误响应时，`Debug` 留在日志里，`Display` 面向 API 调用方，二者信息量不同是有意为之。

`From`/`Into` 是错误传播的关键（第 5 章的 `?` 会自动调用 `From`），也是 axum 提取器与校验错误的常见衔接方式。

### 4.5.4 泛型初识

```rust
pub fn largest<T: PartialOrd + Copy>(list: &[T]) -> Option<T> {
    let mut max = *list.first()?;
    for &item in &list[1..] {
        if item > max {
            max = item;
        }
    }
    Some(max)
}
```

`T: PartialOrd + Copy` 是 trait bound：`T` 必须支持比较（`>`）且能按位复制（`*item`）。`largest(&["apple", "pear"])` 里的 `T = &str` 同样满足要求。泛型的完整规则（`where`、单态化开销）在第 5 章展开。

> **C++ 对照专栏：没有继承，怎么做多态？**
>
> C++ 里“多态”几乎等同于“虚函数 + 基类指针”。Rust 提供了三个层次的工具：
>
> 1. **枚举 + 模式匹配**：封闭集合的多态。变体数量已知且有限（如事件类型、错误类型、状态机），新增变体时编译器强制所有处理点更新。比虚函数更可预测，也不需要堆分配。
> 2. **trait 泛型**：开放集合、编译期已知具体类型。性能最好，类似 C++ 的 CRTP 或 concepts 约束的模板。
> 3. **trait 对象 `dyn Trait`**：真正接近虚函数分派的运行时多态，需要指针（`&dyn` / `Box<dyn>`）且只能调用对象安全的方法。
>
> 另外，Rust 的 `trait` 实现必须与类型或 trait 在同一个 crate（孤儿规则），不会出现 C++ 里 ADL 找重载、接口散落各处的情况。

---

## 4.6 小结与练习

**小结**

- 结构体 + `impl` 组织数据与行为；`self`/`&self`/`&mut self` 决定消耗还是借用；`#[derive]` 自动实现常用 trait。
- 枚举是代数数据类型，`Option`/`Result` 是标准库枚举；`match` 解构 + 穷尽检查是消除“不可能状态”的利器。
- trait 定义行为，默认方法提供复用；静态分发默认优先，`dyn` 用于异质集合与运行时选择。
- `Display` 面向用户，`Debug` 面向调试，`From`/`Into` 连接类型转换。

**练习**

1. 为 `ch04-types` 增加一个 `Member` 结构体（id、name、role），实现 `Summary` trait，并让 `summarize_all` 同时接收 `Book` 与 `Member`。
2. 给 `LibraryEvent` 增加一个 `Renewed { id: u32, days: u32 }` 变体，观察编译器在哪些地方报错，然后补全 `describe` 的匹配分支。
3. 把 `largest` 改写成只要求 `T: PartialOrd`（提示：遍历切片元素引用，返回 `&T` 或 `Option<&T>`），思考 `Copy` 约束在什么情况下是必要的。

下一章我们处理泛型、闭包、迭代器和错误处理。
