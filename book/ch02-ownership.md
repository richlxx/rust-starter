# 第 2 章 类型、变量与所有权

> **本章目标**
>
> - 掌握变量绑定、可变性、shadowing 与基本类型
> - 理解 `String` 与 `&str`、数组与切片的区别
> - 吃透所有权三原则与 move 语义，理解它与 C++ 值语义、右值引用的差异
> - 读懂 `use of moved value` 等编译器报错，并知道如何修复

本章对应代码：`code/snippets/ch02-ownership/`（tag `ch02`）。

---

## 2.1 变量与可变性

Rust 的变量**默认不可变**：

```rust
let x = 5;
x = 6; // 编译错误：cannot assign twice to immutable variable `x`
```

需要修改必须显式声明 `mut`：

```rust
let mut count = 0;
count += 1;
```

这是故意的设计：大多数变量在初始化后不应该被修改，编译器强制你把“会变化的状态”显式标注出来。读代码时，`let` 绑定天然是只读的，省去了一半追踪变量来源的脑力。

### shadowing

Rust 允许用同名的新绑定“遮蔽”旧绑定：

```rust
let spaces = "   ";          // &str
let spaces = spaces.len();   // usize，同名，类型都变了
```

注意 shadowing 与 `mut` 的区别：shadowing 创建的是**新的变量**，可以改变类型；`mut` 是修改同一个变量，类型不变。shadowing 在解析字符串、逐步变换数据时非常好用。

### 常量

```rust
const MAX_LOANS: u32 = 5;
```

`const` 必须标注类型、编译期求值、可定义在任意作用域（包括全局），命名惯例是 `SCREAMING_SNAKE_CASE`。它和 `static` 不同：`static` 是全局内存中的一个固定地址，`const` 是“在用到的地方内联展开”。第 1 章用到的 `std::env::args()` 不需要 const。

---

## 2.2 标量类型

| 类型 | 说明 | 默认 | 备注 |
|---|---|---|---|
| `i8` / `i16` / `i32` / `i64` / `i128` | 有符号整数 | 整数字面量默认 `i32` | `isize` 为指针宽度，索引常用 |
| `u8` / `u16` / `u32` / `u64` / `u128` | 无符号整数 | | `u8` 即字节 |
| `usize` / `isize` | 指针宽度整数 | | 切片长度、索引必须用 `usize` |
| `f32` / `f64` | IEEE 754 浮点 | 默认 `f64` | 没有 `NaN != NaN` 的坑吗？有，浮点比较需注意 |
| `bool` | `true` / `false` | | 条件表达式必须是 `bool`，不像 C++ 有隐式整型转换 |
| `char` | Unicode 标量值，4 字节 | | `'a'`，不是 `u8` |

几个与 C++ 不同的地方：

- **没有隐式类型转换**。`i32` 不能直接赋给 `i64`，需要 `as` 或 `From`/`TryFrom`。`as` 是可能截断的底层转换（例如 `300i32 as u8`），需要小心。
- **整数溢出**：debug 构建下溢出会 panic，release 构建下按二进制补码回绕（wrap）。需要显式语义时用 `wrapping_add` / `checked_add` / `saturating_add`。
- 条件必须是真的 `bool`：`if 1 { }` 编译不过。这消灭了 C++ 里 `if (ptr = nullptr)` 一类笔误。

---

## 2.3 复合类型：元组、数组与切片

### 元组

把多个不同类型的值组合在一起，长度固定：

```rust
let pair: (&str, i32) = ("Rust", 2015);
let (name, year) = pair;     // 解构
println!("{} {}", pair.0, pair.1); // 也可以用下标访问
```

### 数组

长度是类型的一部分：`[T; N]`。数组分配在栈上，长度编译期确定：

```rust
let arr: [i32; 3] = [1, 2, 3];
let zeros = [0u8; 1024];     // 重复初始化
```

### 切片

切片是对连续内存的**借用视图**（指针 + 长度，即“胖指针”，16 字节）：

```rust
let arr = [1, 2, 3, 4, 5];
let slice: &[i32] = &arr[1..4];   // [2, 3, 4]
assert_eq!(slice.len(), 3);
```

切片可以来自数组、`Vec`、字符串。它是函数参数推荐的写法：`fn sum(values: &[i32]) -> i32` 可以接受数组、`Vec`、其他切片，而不用关心数据存在哪里、归谁所有。第 3 章会详细解释切片的借用规则。

---

## 2.4 字符串：String 与 &str

这是 Rust 新手最容易迷糊的地方，也是 C++ 程序员需要特别留意的点。

Rust 有两种常用字符串类型：

| 类型 | 本质 | 所有权 | 可变 | 类比 C++ |
|---|---|---|---|---|
| `String` | `Vec<u8>` 的 UTF-8 封装，堆上分配 | 拥有 | 可以（`&mut`） | `std::string` |
| `&str` | 指向 UTF-8 字节切片的借用 | 不拥有 | 不可变 | `std::string_view` |

- 字符串字面量 `"hello"` 的类型是 `&'static str`，二进制里的一段静态数据。
- `String::from("hello")` 或 `"hello".to_string()` 在堆上分配，拥有所有权。
- 函数参数用 `&str` 最通用：传 `&String` 会自动解引用为 `&str`，传字面量也行；只有需要返回所有权或修改时才用 `String`。

**UTF-8 带来的差异**：Rust 的字符串保证是合法 UTF-8，所以**不能用整数下标取字符**，因为一个字符可能占多个字节：

```rust
let s = String::from("你好");
// s[0] 编译错误：cannot index a string by integer
let first = s.chars().next().unwrap();       // 按字符遍历
let bytes = s.len();                          // 字节长度：6
let count = s.chars().count();                // 字符数量：2
```

拼接字符串常用 `format!`（最清晰）或 `push_str`（追加到已有 `String`）。注意 `s1 + &s2` 会消耗 `s1` 的所有权——这是所有权设计在标准库里的体现，原因下一节就讲。

---

## 2.5 所有权三原则

所有权的规则只有三条：

1. **每个值有且只有一个所有者（owner）**；
2. **同一时刻只能有一个所有者**；
3. **所有者离开作用域时，值会被自动丢弃（drop）**。

Rust 的编译器不需要运行时的 GC，就能在编译期确定每一块堆内存在何时、由谁释放。前两条保证了“不会重复释放、不会悬垂、不会泄漏（有意泄漏除外）”，第三条保证了“必定释放”。

来看 `String` 在堆上的所有权转移：

```rust
let s = String::from("hello"); // s 是堆上 "hello" 的所有者
let t = s;                     // 所有权移动给 t，s 失效
println!("{t}");               // 正确
// println!("{s}");            // 编译错误：borrow of moved value: `s`
```

这里的 `let t = s;` 做的是**移动（move）**，不是拷贝。理解“为什么 Rust 不复制一份”很关键：如果复制，`s` 和 `t` 会同时指向同一块堆内存，离开作用域时就会**双重释放**——这正是 C++ 默认拷贝构造在管理裸指针时最经典的 bug。Rust 在编译期直接禁止使用失效的 `s`。

函数调用也遵循同样的规则：

```rust
fn take_and_len(s: String) -> usize {
    s.len()
} // s 的所有者离开作用域，字符串在此释放

let s = String::from("ownership");
let n = take_and_len(s);   // 所有权移入函数
// println!("{s}");         // 编译错误：s 已被移动
```

### Copy 与 Clone

并非所有类型都会 move。**实现了 `Copy` trait 的类型会在赋值时按位复制**，原变量依然可用。这些类型都在栈上、复制廉价：所有标量类型、`&T` 共享引用、由 Copy 类型组成的元组/数组。`String`、`Vec<T>`、任何实现了 `Drop` 的类型都不能是 `Copy`。

```rust
let a = 42i32;
let b = a;       // 复制，a 和 b 都可用
```

需要“复制一份堆数据”时，显式调用 `.clone()`：

```rust
let a = String::from("hello");
let b = a.clone();   // 深拷贝，a、b 各自拥有独立的堆内存
println!("{a} {b}");
```

Rust 的原则是：**成本必须写在脸上**。写 `=` 时的隐式操作要么是廉价的位拷贝（Copy），要么是移动（零成本、转移所有权）；凡是 O(n) 的深拷贝，你必须写 `.clone()`。没有隐藏的拷贝构造函数。

> **C++ 对照专栏：move 语义到底哪里不同**
>
> | 场景 | C++ | Rust |
> |---|---|---|
> | `T b = a;` | 调用拷贝构造（除非是右值，调用移动构造） | Copy 类型按位复制；否则**移动**，`a` 失效（编译期检查） |
> | “移动”后源对象 | 处于有效但未指定状态，**仍可使用** | **不可再使用**，否则编译错误 |
> | 移动操作 | 需要手写移动构造 / `std::move`，或依赖 Rule of Five | 编译器内建，成员逐个移动；无需 `std::move` |
> | 深拷贝 | 拷贝构造/赋值运算符隐式触发 | 显式 `.clone()` |
> | 析构 | 析构函数，管理资源的类需遵守 Rule of Five | 实现 `Drop::drop`，编译器自动推导移动/析构，无 Rule of Five |
> | 临时对象 | 右值引用、完美转发、`std::forward` | 无右值引用类别系统；移动就是所有权转移 |
>
> 从 C++ 迁移时最容易产生的惯性是“赋值就是拷贝”以及“被 move 的对象还能用”。在 Rust 里，编译器会一遍遍纠正你——这比运行时发现问题好得多。
>
> 另外注意：C++ 的 `std::move` 本身不移动任何东西，只是类型转换；Rust 的“移动”是真实的语义动作，且不需要你显式标注。

---

## 2.6 函数与所有权：三种传递方式

结合 `ch02-ownership` 的代码，总结函数与所有权交互的模式：

```rust
/// 1. 取得所有权：调用者之后不能再用
pub fn take_and_len(s: String) -> usize {
    s.len()
}

/// 2. 借用：只读，不夺走所有权（最常用）
pub fn borrowed_len(s: &str) -> usize {
    s.len()
}

/// 3. 返回所有权：把新值的所有权交给调用者
pub fn make_greeting(name: &str) -> String {
    format!("Hello, {name}!")
}

/// 4. 显式克隆：调用者保留原值，得到独立副本
pub fn duplicated(s: &str) -> String {
    s.to_owned()
}
```

| 参数形式 | 所有权变化 | 适用场景 |
|---|---|---|
| `s: T` | 转移进函数 | 函数要消耗或接管这个值（如存储、转换） |
| `s: &T` | 只读借用 | 大多数只读操作 |
| `s: &mut T` | 可变借用 | 需要在原对象上修改（下一章） |
| 返回值 `-> T` | 转移给调用者 | 构造新值、交出所有权 |

**经验法则**：默认用借用（`&T` / `&str`）；需要修改时用 `&mut T`；真正需要接管所有权（或必须返回新值）时才用 `T`。在库函数参数上写 `&str` 而不是 `&String`，写 `&[T]` 而不是 `&Vec<T>`——后者会限制调用方，前者更通用。

---

## 2.7 切片：不拷贝子集

`first_word` 返回第一个单词，注意它的返回类型是 `&str`，是与输入共享内存的切片：

```rust
pub fn first_word(s: &str) -> &str {
    match s.find(' ') {
        Some(i) => &s[..i],
        None => s,
    }
}
```

切片不复制数据，也不拥有数据。`tests/ownership.rs` 里有一行断言验证了这一点：

```rust
assert_eq!(word.as_ptr(), sentence.as_ptr());
```

切片与原字符串共享同一块内存，所以原字符串在切片存活期间不能被修改——这由借用检查器在下一章解释的生命周期规则保证。

为什么 `first_word` 不返回 `String`？因为复制是浪费；为什么不返回 `&String`？因为 `&str` 更通用。Rust 的字符串 API 设计一直在引导你写高效且通用的签名。

---

## 2.8 RAII 与 Drop

Rust 的 `Drop` trait 相当于 C++ 的析构函数：

```rust
pub struct NoisyDrop(pub &'static str);

impl Drop for NoisyDrop {
    fn drop(&mut self) {
        println!("[drop] {}", self.0);
    }
}
```

运行 `cargo run -p ch02-ownership` 会看到 `[drop] main guard` 在 `main 即将结束` 之后打印：**变量在离开作用域时自动析构，顺序与声明顺序相反**（后进先出，与栈展开一致）。局部变量提前 `drop(x)` 也可以手动触发。

`Drop` 的实际价值：`String`、`Vec`、`File`、`MutexGuard`、数据库连接等所有持有资源的类型，都靠它保证资源释放——这就是 **RAII（资源获取即初始化）**。Rust 中 `MutexGuard` 离开作用域自动解锁、数据库事务 guard 离开作用域自动回滚（第 16 章会用到），都建立在 `Drop` 之上。

> **注意**：实现了 `Drop` 的类型不能是 `Copy`，也不能使用“部分移动”（partial move）后继续整体使用。编译器在 `drop` 时会检查对象是否完整。

---

## 2.9 编译器报错解读：E0382

`ch02-ownership` 的文档测试里藏了几段故意编译失败的代码，它们的报错是新手最常见的 E0382：

```rust
let s = String::from("hello");
let t = s;          // s 的所有权被移动给 t
println!("{s}");    // 编译错误：borrow of moved value: `s`
```

编译器会提示：

```text
error[E0382]: borrow of moved value: `s`
  |
   | let t = s;
   |         - value moved here
   | println!("{s}");
   |            ^ value borrowed here after move
   = note: move occurs because `String` does not implement the `Copy` trait
```

三种修复方式，对应三种真实需求：

1. **确实需要两个独立的值** → `let t = s.clone();`
2. **后面还要用原值，函数只需要读取** → 改成借用：`borrowed_len(&s)` 或 `let t = &s;`
3. **不再需要原值** → 删掉后面的使用即可

同理，函数调用后再用变量：

```rust
fn consume(s: String) {}

let s = String::from("hello");
consume(s);
consume(s); // 编译错误：use of moved value: `s`
```

第三个文档测试展示闭包与线程的所有权要求：

```rust
let s = String::from("hello");
let handle = std::thread::spawn(|| println!("{s}"));
handle.join().unwrap();
```

错误是 `closure may outlive the current function, but it borrows s`——线程可能在 `s` 被释放后才运行。第 6 章会讲如何用 `move` 把所有权交给线程。

**记住这条排错直觉**：E0382 出现时，先问自己“这个值应该由谁拥有？”，通常答案是要么 `clone`（有意的复制）、要么借用（不转移所有权）、要么调整顺序（所有权早点归还）。不要条件反射地到处 `clone`，那是把 Rust 写成“带 GC 的慢语言”的最快方式。

---

## 2.10 小结与练习

**小结**

- 变量默认不可变，`mut` 显式声明可变，shadowing 创建新绑定。
- 标量类型无隐式转换，溢出行为分 debug/release，索引必须用 `usize`。
- `String` 拥有堆数据，`&str` 是借用切片，函数参数优先 `&str`。
- 所有权三原则：唯一所有者、同一时刻一个所有者、所有者离开作用域自动 drop。
- Rust 的赋值默认是 move（非 Copy 类型），源变量不可再用；深拷贝必须显式 `.clone()`。
- `Drop` 是 RAII 的基石，析构顺序与声明相反。

**练习**

1. 写一个函数 `fn reverse_words(s: &str) -> String`，返回单词顺序反转后的新字符串（例如 `"hello rust world"` → `"world rust hello"`），并用测试覆盖空串与单个单词。
2. 在 `tests/ownership.rs` 中添加测试，验证 `Vec<i32>` 与 `String` 赋值后的移动行为（可以先在注释中写清楚哪一行会导致编译错误，再思考为什么不能用 `#[test]` 包住编译失败的代码）。
3. 给一个自定义类型实现 `Drop`（例如打印自己名字的 `Ticket`），在 `main` 中创建两个、手动 `drop` 其中一个，观察析构顺序，并解释输出顺序。
