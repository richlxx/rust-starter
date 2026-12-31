# 第 3 章 借用、生命周期与智能指针

> **本章目标**
>
> - 掌握共享引用与可变引用、借用规则与 NLL
> - 理解生命周期标注：什么时候需要写、怎么写、为什么大多数时候不用写
> - 会用 `Box`、`Rc`、`Arc`、`RefCell`、`Mutex`、`Weak`，并知道怎么选
> - 读懂借用检查器最常见的 E0502、E0499、E0597 报错

本章对应代码：`code/snippets/ch03-borrow/`（tag `ch03`）。

---

## 3.1 为什么需要借用

第 2 章里，函数要么拿走所有权，要么把所有权返回去——这显然不方便：

```rust
fn borrowed_len(s: &str) -> usize { s.len() }
```

我们只想读一眼字符串长度，不想为了这个把 `String` 交出去再拿回来。**借用（borrow）** 就是“临时使用而不获取所有权”，对应 C++ 的引用/指针，但由编译器严格检查有效性。

Rust 的引用有两种：

- `&T`：共享引用（shared reference），只读，可同时存在多个；
- `&mut T`：可变引用（mutable reference），独占，可读写，同一作用域只能有一个。

---

## 3.2 借用规则与 NLL

借用检查器的核心规则只有两条：

1. **在任意时刻，对同一份数据，要么只有一个可变引用，要么有任意多个不可变引用，二者不能共存。**（读写互斥）
2. **引用必须始终有效**：被引用的值必须在引用的整个使用期内存活。

把第一条拆开看，就是编译器拦下的两类经典错误：

**共享期间不可变**（E0502）：

```rust
let mut data = vec![1, 2, 3];
let first = &data[0];   // 不可变借用
data.push(4);           // 编译错误：已有不可变借用时不能可变借用
println!("{first}");
```

**可变引用独占**（E0499）：

```rust
let mut data = vec![1, 2, 3];
let a = &mut data;
let b = &mut data;      // 编译错误：同一作用域只能有一个可变借用
a.push(4);
b.push(5);
```

为什么这么严？因为 `data.push(4)` 可能重新分配缓冲区，`first` 就会变成悬垂指针；两个可变引用则可能导致数据竞争或迭代器失效。C++ 里这些是 **未定义行为 / UB**，靠人小心；Rust 把它们变成了编译错误。

### NLL（Non-Lexical Lifetimes）

“同一作用域”其实不准确。Rust 自 2018 版起使用 NLL：**借用在最后一次使用之后立即结束**，而不是等到作用域结束。因此下面这段是合法的：

```rust
let mut data = vec![1, 2, 3];
let first = &data[0];
println!("{first}");    // first 的最后一次使用
data.push(4);           // 此时 first 的借用已结束，可以可变借用
```

只要在 `push` 之前不再使用 `first`，编译器就放行。这大大减少了“为了借用检查器而多套一层 `{}`”的情况。

> **C++ 对照专栏：引用不是指针**
>
> | 特性 | C++ 引用 `T&` | Rust 引用 `&T` / `&mut T` |
> |---|---|---|
> | 能否为空 | 引用不能，指针可以 | 不能为空（空值用 `Option<&T>`） |
> | 能否重新绑定 | 不能（但可通过指针改指向） | 不能，但变量可 shadow |
> | 可变性 | 取决于 `const` 修饰与底层对象 | 引用类型本身区分 `&T` / `&mut T` |
> | 别名规则 | 无强制约束 | `&mut` 独占，借用检查器强制 |
> | 悬垂引用 | 可能发生（UB） | 编译错误 |
> | 跨线程共享 | 无约束 | `Send`/`Sync` 约束（第 6 章） |
>
> 一句话：Rust 的 `&T` 近似 `const T*`（非空、只读、只读期间不可写），`&mut T` 近似 `T*` 加上“唯一指针”的强制保证。C++ 中 `restrict` 只是编译器优化提示，Rust 的 `&mut` 则是语言层面的独占性保证，这也是 LLVM 能为 Rust 生成更激进优化的原因之一。

---

## 3.3 生命周期

### 3.3.1 为什么需要生命周期标注

借用规则第二条要求“引用必须始终有效”，编译器需要知道多个引用之间的存活关系。大多数时候它能自动推断；当函数签名的输入输出关系**有歧义**时，需要你用 `'a` 这样的生命周期参数把关系写出来。

典型例子——返回两个输入中较长者：

```rust
pub fn longest<'a>(x: &'a str, y: &'a str) -> &'a str {
    if x.len() >= y.len() { x } else { y }
}
```

`<'a>` 的意思是：两个入参和返回值共享同一个生命周期，返回的引用不会活得比任何一个入参更久。调用者不需要写生命周期，编译器自动把 `'a` 推断为两个实参存活期的交集。

关键认知：**生命周期标注不改变任何引用的实际存活时间，它只是向编译器描述约束关系。** 你不能通过多写几个 `'a` 让一段悬垂代码变得合法。

### 3.3.2 结构体中的引用

结构体若持有引用，就必须带生命周期参数：

```rust
pub struct Excerpt<'a> {
    pub part: &'a str,
}

impl<'a> Excerpt<'a> {
    pub fn new(text: &'a str) -> Self {
        let end = text.find('.').map(|i| i + 1).unwrap_or(text.len());
        Self { part: &text[..end] }
    }
}
```

`Excerpt` 不能比它借用的 `text` 活得更久，否则编译器报错。绝大多数情况下结构体持有引用会导致生命周期到处传染，这也是为什么业务代码里结构体通常持有 `String` 而不是 `&str`。

### 3.3.3 生命周期省略规则

如果每个引用都要手写 `'a`，代码会变得很难读。Rust 有三条省略规则，满足时不需要写：

1. 每个引用参数都有自己的生命周期参数；
2. 如果只有一个输入生命周期参数，那么输出生命周期与它相同（`fn first_word(s: &str) -> &str` 等价于 `fn first_word<'a>(s: &'a str) -> &'a str`）；
3. 如果有 `&self` 或 `&mut self`，输出生命周期默认与 `self` 相同。

三条都不满足才需要显式标注（例如多个引用参数且有返回值时，如 `longest`）。

### 3.3.4 常见报错解读（E0597 / E0515）

```rust
let outer;
{
    let inner = String::from("inner");
    outer = &inner;     // E0597: `inner` does not live long enough
}
println!("{outer}");
```

编译器给出的解释是 `inner` 在代码块结束时被 drop，而借用的存活时间必须覆盖 `outer` 的使用。

另一个常见错误是从函数返回局部变量的引用：

```rust
fn dangling() -> &String {
    let s = String::from("never returned");
    &s
}
```

编译器会提示 `missing lifetime specifier`（E0106），因为返回值没有可关联的输入生命周期；即使你强行标上 `'static`，也会因为 `s` 不是 `'static` 而报错。修法只有两个：返回 `String` 交出所有权，或从参数借用。

> **提示**：遇到生命周期报错时，优先考虑“是不是不该存引用”。把结构体字段改成 `String`、把函数改成返回拥有所有权的值，往往能消掉 90% 的生命周期标注。生命周期是描述关系的工具，不是解决设计问题的魔法。

---

## 3.4 智能指针

所有权保证了“谁负责释放”，但有些场景需要绕开默认规则：把数据放堆上、让多个所有者共享、或者让不可变绑定里的数据可变。Rust 的标准库为此提供了一组**智能指针**——它们实现了 `Deref`（像引用一样使用）与 `Drop`（自动清理）。

### 3.4.1 Box\<T\>：唯一所有权的堆分配

```rust
pub fn boxed_len(s: &str) -> usize {
    let boxed: Box<String> = Box::new(s.to_owned());
    boxed.len()
}
```

`Box<T>` 把值放到堆上，栈上只留一个指针，拥有唯一所有权（类比 `std::unique_ptr`），没有任何额外运行时开销。常见用途：

- 递归类型（如链表节点 `enum List { Cons(i32, Box<List>), Nil }`），否则类型大小无限；
- 大对象避免栈拷贝；
- 存放 trait 对象：`Box<dyn Trait>`。

### 3.4.2 Rc\<T\>：单线程引用计数共享

多个变量需要共同拥有同一份只读数据时：

```rust
let shared = Rc::new(vec![1, 2, 3]);
let second = Rc::clone(&shared);       // 计数 +1，不拷贝数据
assert_eq!(Rc::strong_count(&shared), 2);
```

`Rc::clone` 只增加计数，不会克隆内部数据。`Rc` 只能用于**单线程**（它不满足 `Send`）。它不能给你可变性——需要可变共享时叠加 `RefCell`（见下）。

**循环引用**：如果两个 `Rc` 互相持有，计数永远不会归零，内存泄漏。解决办法是其中一边改用 `Weak<T>`：

```rust
pub fn weak_reference_counts() -> (usize, usize, usize) {
    let owner = Rc::new(String::from("shared"));
    let weak = Rc::downgrade(&owner);              // 不增加强引用计数
    let (strong_before, weak_count) = (Rc::strong_count(&owner), Rc::weak_count(&owner));
    let upgraded = weak.upgrade().expect("owner is still alive");
    let strong_during = Rc::strong_count(&owner);
    drop(upgraded);
    (strong_before, weak_count, strong_during)     // (1, 1, 2)
}
```

`Weak::upgrade` 在所有者仍存活时返回 `Option<Rc<T>>`，否则返回 `None`。树/图的父指针、缓存索引等场景会用到。

### 3.4.3 RefCell\<T\>：运行期借用检查

`RefCell<T>` 允许你通过 `&RefCell<T>` 获得 `&mut T`：

```rust
pub fn refcell_demo() -> Vec<i32> {
    let cell = RefCell::new(vec![1, 2]);
    cell.borrow_mut().push(3);   // 运行时可变借用
    cell.borrow().clone()        // 运行时不可变借用
}
```

规则从编译期挪到了运行期：`borrow()` / `borrow_mut()` 返回带借用的守卫，若在同一个作用域里冲突（例如同时持有 `borrow_mut` 和 `borrow`），程序会 **panic** 而不是编译失败。`RefCell` 只能用于单线程（它不满足 `Sync`）。

组合起来，`Rc<RefCell<T>>` 就是单线程的“共享可变数据”，在树/图、测试替身等场景常见。但要注意：**业务代码能不用就尽量不用**，它把错误推迟到了运行时，且容易形成循环引用。

### 3.4.4 Cell\<T\>

`Cell<T>` 是 `RefCell` 的简化版：通过 `get`/`set` 整体复制进出，不需要借用检查，只适用于 `Copy` 类型（或 `take`/`replace`）。常见于计数器、配置开关。

### 3.4.5 Arc\<T\>：线程安全的引用计数

`Arc<T>` = Atomic Reference Counted，可以跨线程共享只读数据。它和 `Rc` 接口几乎一样，区别是计数用原子操作维护，因此 `Arc<T>` 是 `Send + Sync`（当 `T: Send + Sync` 时）。

### 3.4.6 Mutex\<T\>：线程安全的内部可变性

Rust 没有“共享可变状态”的裸露入口，必须通过锁：

```rust
pub fn parallel_counter(threads: usize, increments_per_thread: usize) -> usize {
    let counter = Arc::new(Mutex::new(0usize));
    let mut handles = Vec::with_capacity(threads);
    for _ in 0..threads {
        let counter = Arc::clone(&counter);
        handles.push(std::thread::spawn(move || {
            for _ in 0..increments_per_thread {
                let mut guard = counter.lock().expect("mutex poisoned");
                *guard += 1;
            } // guard 在此释放，锁自动归还
        }));
    }
    for handle in handles {
        handle.join().expect("worker panicked");
    }
    *counter.lock().expect("mutex poisoned")
}
```

几个要点：

- `lock()` 返回 `MutexGuard`，它实现了 `DerefMut`，可当 `&mut T` 使用；
- 离开作用域时 `Guard` 自动 `drop` 解锁（RAII），**忘记解锁在 Rust 里不可能发生**；
- `expect("mutex poisoned")`：如果持锁线程 panic，锁会被标记为“中毒”，这里选择直接 panic；生产代码可将中毒视为内部错误；
- 死锁仍是你的责任：同时持有两把锁且加锁顺序不一致就会死锁，这与语言无关。

**`Arc<Mutex<T>>` 是跨线程共享可变状态的默认组合**：`Arc` 负责共享所有权，`Mutex` 负责互斥访问。等第 9 章进入 Tokio 后，我们还会见到异步版本的 `tokio::sync::Mutex`，并讨论为何“不要跨 `.await` 持有 `std::sync::Mutex`”。

### 3.4.7 如何选择

| 需求 | 选择 | 借用检查时机 |
|---|---|---|
| 唯一的堆所有权 / 递归类型 / trait 对象 | `Box<T>` | 编译期 |
| 单线程多个所有者，只读 | `Rc<T>` | 编译期 |
| 单线程共享 + 可变 | `Rc<RefCell<T>>` | 运行期（冲突 panic） |
| 跨线程多个所有者，只读 | `Arc<T>` | 编译期 |
| 跨线程共享 + 可变 | `Arc<Mutex<T>>` | 运行期（互斥阻塞） |
| 避免 `Rc` 循环引用 | `Weak<T>` | — |

> **C++ 对照专栏：智能指针与共享可变性**
>
> | C++ | Rust | 差异 |
> |---|---|---|
> | `std::unique_ptr<T>` | `Box<T>` | 同样零开销；Rust 中无 `release()`，通过 `Box::into_raw` 等显式不安全操作转移给 FFI |
> | `std::shared_ptr<T>` | `Arc<T>`（跨线程）/ `Rc<T>`（单线程） | C++ 一个类型通吃；Rust 按线程安全拆分，单线程更省原子开销 |
> | `std::weak_ptr<T>` | `Weak<T>` | 用法类似，`upgrade`/`lock` 返回 `Option` |
> | `mutable` 成员 / `const_cast` | `RefCell<T>` / `Cell<T>` / `Mutex<T>` | Rust 把内部可变性显式放在类型里，且强制运行时检查 |
> | `std::mutex` + `lock_guard` | `std::sync::Mutex<T>` | Rust 把数据装在锁里，不通过锁就拿不到数据，从类型上杜绝“忘加锁” |
> | `shared_ptr` 的引用计数竞争 | `Rc` 与 `Arc` 分离 | `Rc` 跨线程会直接编译失败（不实现 `Send`/`Sync`） |
>
> C++ 里“这个对象还有谁在用、会不会被并发改、锁保护的是哪块数据”全靠约定；Rust 把这三件事写进了类型系统。

---

## 3.5 小结与练习

**小结**

- 借用规则：多个不可变或一个可变，读写互斥；NLL 让借用在最后一次使用后结束。
- 生命周期标注只描述引用间的关系，不改变实际存活时间；能返回所有权或持有 `String` 时就不要存引用。
- `Box` 唯一堆所有权，`Rc`/`Arc` 多所有权共享，`RefCell`/`Mutex` 提供内部可变性，`Weak` 打破循环引用。
- `Arc<Mutex<T>>` 是跨线程共享可变状态的默认组合。

**练习**

1. 实现一个固定容量、FIFO 的 `RingBuffer<T>`（用 `Vec<Option<T>>` 或 `VecDeque<T>`），写出 `push`、`pop`、`len` 与至少 3 个测试。
2. 用 `Rc<RefCell<Vec<String>>` 模拟“两个订阅者共享同一个消息列表”，验证借用冲突：先 `borrow_mut` 再 `borrow` 会发生什么？用 `#[should_panic]` 写一个测试固定这个行为。
3. 把 `parallel_counter` 改成使用 `AtomicUsize`（`fetch_add`），比较两种写法在需要“多个字段保持一致”时各自的适用性。

下一章进入自定义类型、枚举、模式匹配与 trait——Rust 类型系统的下半场。
