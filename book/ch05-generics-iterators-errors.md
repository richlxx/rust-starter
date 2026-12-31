# 第 5 章 泛型、闭包、迭代器与错误处理

> **本章目标**
>
> - 掌握泛型函数、泛型结构体、trait bound 与 `where`，理解与 C++ 模板的差异
> - 理解闭包与 `Fn`/`FnMut`/`FnOnce`，能返回带状态的闭包
> - 熟悉迭代器适配器与消费器，写出清晰高效的链式代码
> - 掌握 `Result`/`?`、`thiserror` 与 `anyhow` 的分工，理解 panic 与错误的边界

本章对应代码：`code/snippets/ch05-generics/`（tag `ch05`）。

---

## 5.1 泛型

泛型让同一段代码适用于多种类型，同时保持类型安全与性能。

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: u64,
}

impl<T> Page<T> {
    pub fn new(items: Vec<T>, total: u64) -> Self {
        Self { items, total }
    }

    pub fn map<U, F>(self, f: F) -> Page<U>
    where
        F: FnMut(T) -> U,
    {
        Page { items: self.items.into_iter().map(f).collect(), total: self.total }
    }
}
```

- `Page<T>` 是泛型结构体；`impl<T> Page<T>` 里的方法适用于任意 `T`。
- `map<U, F>` 再引入两个泛型参数：`U` 是转换后的元素类型，`F` 是闭包类型。`where F: FnMut(T) -> U` 是 trait bound 的另一种写法，复杂约束时比行内写法更清晰。
- 调用 `Page::new(vec![1, 2, 3], 100).map(|x| x * 2)` 时，编译器推断出 `T = i32`、`U = i32`。

### 单态化

Rust 泛型在编译期**单态化**：为每个实际用到的具体类型生成一份专用代码。因此泛型调用的性能与手写具体类型完全一致，代价是二进制体积可能膨胀、编译时间变长。

### 与 C++ 模板对比

| 维度 | C++ 模板 | Rust 泛型 |
|---|---|---|
| 约束声明 | 鸭子类型（看用到了什么成员，或 C++20 concepts） | trait bound 显式声明 |
| 报错时机 | 实例化时才报错，错误信息可能很长 | 定义处就检查约束；调用处报约束不满足 |
| 特化 | 全特化/偏特化 | 不允许特化，靠 trait 实现或单独函数 |
| 分离编译 | 模板实现通常必须放头文件 | 泛型可直接编译进库（自带 MIR），无需暴露源码 |
| 运行时开销 | 零（单态化） | 零（单态化） |
| 动态多态替代 | 虚函数 | `dyn Trait` |

> **提示**：Rust 的 trait bound 看起来比模板多了约束，但换来的是错误发生在定义泛型函数的那一刻，而不是调用方实例化时的“模板报错瀑布”。编写后端代码时，你会花更多时间写 `where`，更少时间读几十屏的模板错误。

---

## 5.2 闭包

闭包是可以捕获环境的匿名函数：

```rust
pub fn apply_twice<F>(f: F, x: i32) -> i32
where
    F: Fn(i32) -> i32,
{
    f(f(x))
}

let offset = 10;
apply_twice(|x| x * offset, 2); // 闭包借用外部变量 offset
```

### 三种捕获方式与三个 trait

闭包按“如何使用捕获的变量”自动选择捕获方式，对应三个 trait：

| trait | 能力 | 典型场景 |
|---|---|---|
| `FnOnce` | 只能调用一次（会消耗捕获的值） | `move` 走一个 `String` |
| `FnMut` | 可多次调用，可修改捕获的变量 | 计数器、累加器 |
| `Fn` | 可多次调用，只读捕获的变量 | 大多数 `map`/`filter` 回调 |

三者是包含关系：实现 `Fn` 的闭包也实现 `FnMut`，实现 `FnMut` 的也实现 `FnOnce`。函数参数写 `F: Fn(i32) -> i32` 表示“可以按不可变方式反复调用”。

### 返回带状态的闭包

```rust
pub fn make_counter(start: i32) -> impl FnMut() -> i32 {
    let mut current = start;
    move || {
        let value = current;
        current += 1;
        value
    }
}
```

- `move` 把 `current` 的所有权移入闭包（因为闭包要活得比函数体久）。
- 返回类型 `impl FnMut() -> i32` 表示“返回某个实现了 `FnMut` 的不透明类型”。调用方只知道它能被反复调用，不知道具体类型。
- 调用 `let mut counter = make_counter(5);` 后，每次 `counter()` 依次返回 5、6、7。注意闭包本身需要 `mut` 绑定，因为调用它需要可变借用。

### 与 C++ 的对照

C++ 的 lambda 捕获列表（`[&]`、`[=]`、`[x = std::move(x)]`）是显式声明捕获方式的。Rust 相反：**捕获方式自动推导，但每个闭包必须满足调用点的 trait 约束**（例如 `FnMut` 要求闭包不消耗被捕获变量）。C++ lambda 没有对应 `FnOnce`/`FnMut`/`Fn` 的类型分类，消耗性捕获的问题在 C++ 中往往要到运行时才暴露。

---

## 5.3 迭代器

Rust 的 `Iterator` trait 只有一个必须方法：

```rust
pub trait Iterator {
    type Item;
    fn next(&mut self) -> Option<Self::Item>;
}
```

习惯用法是“**适配器链 + 一个消费器**”：适配器是惰性的，消费器才真正驱动计算。

```rust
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
```

拆解这段代码：

1. **生产者**：`text.split(闭包)` 按非字母数字切分得到迭代器；闭包 `|c: char| !c.is_alphanumeric()` 作为 `Pattern` 的判定函数。
2. **适配器**（惰性）：`.filter(...)` 过滤空串，`.map(str::to_lowercase)` 把每个词转成小写 `String`。注意 `str::to_lowercase` 是函数，可以直接当闭包传给 `map`。
3. **消费器**：`for word in ...` 循环（`for` 是迭代器的语法糖）真正驱动整条链。
4. **HashMap::entry**：`counts.entry(word).or_insert(0)` 返回 `&mut usize`，`+= 1` 直接在原地累加，避免“先查再插”的两次哈希。**这是 Rust 里计数器最常见的惯用法。**
5. **收集与排序**：`counts.into_iter().collect()` 消耗 HashMap 变成 `Vec<(String, usize)>`；`sort_by` 配合 `then_with` 实现“频率降序，同频字典序升序”。

常用适配器速查：

| 适配器 | 作用 |
|---|---|
| `map` / `filter` / `filter_map` | 转换 / 过滤 / 过滤并转换 |
| `take` / `skip` / `take_while` | 截取 |
| `zip` / `enumerate` / `chain` | 配对 / 加下标 / 拼接 |
| `flat_map` / `flatten` | 展开嵌套 |
| `collect` / `sum` / `count` / `fold` / `any` / `all` / `find` | 消费器 |

**零成本抽象**：迭代器链会被编译器优化成与手写循环几乎相同的机器码，不必因为“性能”而放弃链式写法。需要提前终止循环时，`.find`/`.any`/`.take` 等适配器比手写 `break` 更清晰。

### `for` 循环与所有权

```rust
for item in &vec { ... }        // item: &T，借用
for item in &mut vec { ... }    // item: &mut T，可变借用
for item in vec { ... }         // item: T，消耗 Vec
```

`&vec` 等价于 `vec.iter()`，`&mut vec` 等价于 `vec.iter_mut()`，直接 `vec` 等价于 `vec.into_iter()`。为什么 `.map` 使用 `into_iter()`？因为 `Page::map` 消耗了 `self`，把元素的所有权交了出去。**所有权意识应该贯穿在你写的每一行迭代器代码里。**

---

## 5.4 常用集合速览

| 集合 | 要点 |
|---|---|
| `Vec<T>` | 连续动态数组；`push`/`pop`/`iter`/`retain`/`sort_by`/`extend`；`get(i)` 返回 `Option<&T>`，`v[i]` 越界会 panic |
| `HashMap<K, V>` | 哈希表；`entry` API、`get`、`remove`、`iter`；键需要 `Eq + Hash` |
| `BTreeMap<K, V>` | 有序映射；需要范围查询或按序遍历时使用 |
| `VecDeque<T>` | 双端队列，FIFO 队列/双端操作 |
| `HashSet<T>` / `BTreeSet<T>` | 去重集合 |

`Vec` 的 `get` 与下标索引的取舍：越界是编程错误就用 `v[i]`（panic 暴露 bug）；越界是合理输入就用 `v.get(i)`（返回 `Option`）。这不是风格问题，而是“这个错误属于谁”的设计问题——同样的思路会贯穿全书的错误处理。

---

## 5.5 错误处理

这是从 C++ 转来的读者最需要调整思维的地方：**Rust 没有异常**。

### 5.5.1 panic 与 Result

| | `panic!` | `Result<T, E>` |
|---|---|---|
| 含义 | 程序有 bug，无法继续 | 可预期的失败（校验失败、不存在、冲突、IO 错误） |
| 处理方式 | 栈展开（或 abort）终止当前线程 | 调用者显式处理 |
| 是否写进类型 | 否 | 是 |
| 类比 | `assert` / `abort` | `std::expected` / 错误码，但强制检查 |

panic 适合：数组越界、违反内部不变量、`unwrap()` 一个“不可能失败”的 `Result`。**永远不要用 `unwrap()` 处理用户输入导致的失败**——那是 `Result` 的职责。

### 5.5.2 `?` 运算符与自定义错误

```rust
#[derive(Debug, Error, PartialEq)]
pub enum ScoreError {
    #[error("`{input}` 不是合法整数")]
    NotANumber { input: String },
    #[error("分数 {0} 超出范围 0..=100")]
    OutOfRange(i32),
}

pub fn parse_score(input: &str) -> Result<u8, ScoreError> {
    let value: i32 = input
        .trim()
        .parse()
        .map_err(|_| ScoreError::NotANumber { input: input.to_owned() })?;
    match u8::try_from(value) {
        Ok(v) if v <= 100 => Ok(v),
        _ => Err(ScoreError::OutOfRange(value)),
    }
}
```

- `#[derive(Error)]` 来自 `thiserror`，根据 `#[error("...")]` 自动实现 `Display` 与 `std::error::Error`。`{input}` / `{0}` 会嵌入字段值。
- `?` 运算符：遇到 `Err` 就把错误返回（若错误类型不同，会尝试 `From` 转换）；遇到 `Ok` 就取出值。它只能用在返回 `Result`/`Option` 的函数里。
- 显式 `map_err` 把标准库的 `ParseIntError` 转换成自己的领域错误；也可以用 `#[from]` 让 `?` 自动转换，代价是错误里不带额外上下文。
- `u8::try_from(value)` 是可能失败的整数转换，返回 `Result<u8, TryFromIntError>`；与 `as` 的截断转换形成对比。

### 5.5.3 thiserror 与 anyhow 的分工

| crate | 用在哪 | 特点 |
|---|---|---|
| `thiserror` | 库、领域层、可枚举的错误类型 | 为每个变体写 `Display`，调用者可以 `match` |
| `anyhow` | 二进制入口、`main`、脚本、胶水层 | `anyhow::Error` 可装任意错误 + 上下文，适合“不关心具体类型，只要带上下文的报告” |

`ch05-generics/src/main.rs` 展示了 `anyhow` 的应用层用法：

```rust
use anyhow::{Context, Result, bail};
use ch05_generics::{parse_score, top_words};

fn main() -> Result<()> {
    let text = "the quick brown fox jumps over the lazy dog the end";
    for (word, count) in top_words(text, 3) {
        println!("{word:>5} × {count}");
    }

    let score = parse_score("88").context("解析分数失败")?;
    println!("score = {score}");

    if score < 60 {
        bail!("分数 {score} 未及格");
    }
    Ok(())
}
```

- `main` 返回 `anyhow::Result<()>`，错误会自动打印并返回非零退出码。
- `.context("解析分数失败")?` 给底层错误附加一层说明，排查时能看到完整的错误链。
- `bail!` 等价于 `return Err(anyhow!("..."))`。

**规则**：能被调用者处理或分类的错误，用 `thiserror` 定义明确类型；只在程序边界汇总、打印、记录的，用 `anyhow`。本项目的 `AppError`（第 13 章）会用 `thiserror` 定义所有对外的错误分类，把内部错误映射为统一响应。

> **C++ 对照专栏：异常 → Result 之后，代码会有什么变化**
>
> | 关注点 | C++ 异常 | Rust `Result` |
> |---|---|---|
> | 错误进入类型签名 | 否（`throw` 可以来自任何调用） | 是（`fn f() -> Result<T, E>`） |
> | 忘处理错误 | 可能静默传播或 `catch(...)` 吞掉 | 不处理就编译不过（`#[must_use]` + `Result`） |
> | 运行时开销 | 栈展开与 RTTI，或错误码路径 | 无栈展开（除非 panic）；`Result` 通常走寄存器返回 |
> | 错误类型多态 | 基类 + 继承 | `enum` 或 `Box<dyn Error>`；或者 `thiserror`/`anyhow` |
> | 构造/析构中抛异常 | 复杂且容易 UB | 析构中 panic 就是灾难（双重 panic = abort），工程上禁止 |
> | 性能敏感路径 | 常禁用异常改错误码 | `Result` 没有这个负担 |
>
> 从 C++ 到 Rust，一个重要的思维转变是：**错误是值，不是控制流的意外**。你不再问“这里会不会 throw”，而是问“这个函数的错误类型是什么、我需要处理哪几种”。

---

## 5.6 小结与练习

**小结**

- 泛型 + trait bound 在编译期单态化，零运行时开销，错误在定义处暴露。
- 闭包按 `Fn`/`FnMut`/`FnOnce` 分类捕获与调用能力；`move` 闭包 + `impl FnMut` 可以返回带状态的行为。
- 迭代器链“惰性适配器 + 消费器”既清晰又高效；`entry` API 是计数器惯用法。
- 可预期失败用 `Result` + `?`，领域错误用 `thiserror`，应用边界用 `anyhow`；`panic` 只留给 bug。

**练习**

1. 实现 `fn group_by_initial(words: &[String]) -> BTreeMap<char, Vec<String>>`：按首字母分组并保持组内输入顺序，结果按键有序；用迭代器与 `entry` 实现，并写测试。
2. 给 `ch05-generics` 增加 `enum ConfigError`：`Missing { key: String }` 与 `InvalidPort { value: String }`，实现 `From<std::num::ParseIntError>`，写一个 `parse_port(&str) -> Result<u16, ConfigError>` 并用 `?` 传播。
3. 用 C++ 写一段会抛异常的函数并调用它，思考：如果把“错误”换成 `Result<T, E>`，哪些函数签名需要改变？列出你想到的所有影响。

下一章：模块、并发与异步入门——为进入 Axum 做最后准备。
