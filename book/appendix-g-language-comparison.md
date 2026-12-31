# 附录 G C++/Go/Java 与 Rust 概念对照速查

本附录面向有 C++、Go 或 Java 经验、刚接触 Rust 的读者，用一张张对照表与代码片段把熟悉的概念映射到 Rust，并总结最需要转变的思维习惯。它不是语法全集，而是“读本书代码时最常产生疑问的地方”的速查。

## G.1 心智模型：最大的五个转变

| 主题 | C++ | Go | Java | Rust |
|---|---|---|---|---|
| 内存管理 | 手动 / RAII / 智能指针 | GC（并发三色标记） | GC（分代） | 编译期所有权 + RAII `Drop`，无 GC |
| 空值 | 裸指针 / `std::optional` | `nil`（接口/指针/切片/map 可 nil） | `null`（所有引用） | `Option<T>`，无 null |
| 错误 | 返回码 / 异常 / `expected` | 多返回值 `(T, error)` | 受检/非受检异常 | `Result<T, E>` + `?`，无异常（panic 仅用于 bug） |
| 继承与多态 | 虚函数 + 多继承 | 隐式接口（鸭子类型） | 类继承 + 接口 | Trait + 组合，无继承；静态泛型或 `dyn` |
| 并发安全 | 程序员负责（数据竞争是 UB） | goroutine + channel（仍有数据竞争可能） | 线程 + 锁，`volatile`/并发包 | `Send`/`Sync` 编译期检查；`Rc`/`RefCell` 与 `Arc`/`Mutex` 区分 |

一句话总结：**Rust 把 C++ 里“你自己保证正确”的大量规则（生命周期、别名、数据竞争、资源释放、可空性）搬进了类型系统和编译器。**

## G.2 核心语法与语义对照

### 变量、可变性与常量

```cpp
// C++
const int x = 1;
int y = 2; y = 3;
constexpr int MAX = 100;
```

```go
// Go
const X = 1
y := 2
y = 3
```

```java
// Java
final int x = 1;
int y = 2;
y = 3;
```

```rust
// Rust
let x = 1;          // 不可变，默认就是 final/const
let mut y = 2;      // 显式声明可变
y = 3;
const MAX: i32 = 100; // 编译期常量
```

### 所有权 vs 拷贝/引用

```cpp
// C++：拷贝构造函数被隐式调用，move 需 std::move
std::string a = "hello";
std::string b = a;            // 拷贝
std::string c = std::move(a); // 移动后 a 处于有效但未指定状态
```

```rust
// Rust：赋值默认移动；需要拷贝时显式 clone
let a = String::from("hello");
let b = a;                    // a 的所有权移动给 b，此后使用 a 编译报错
// let c = a.clone();         // 需要两份数据时显式克隆
let n = 42;                   // i32 实现 Copy：let m = n 后两者都可用
```

借用规则：

```rust
fn print_len(s: &str) -> usize { s.len() }       // 共享借用 &T，只读，可同时存在多个
fn push(s: &mut String, ch: char) { s.push(ch); } // 可变借用 &mut T，同一时刻只能有一个

let mut s = String::from("rust");
print_len(&s);
push(&mut s, '!');
// let r1 = &s; let r2 = &mut s; // 编译错误：不可同时共享与可变
```

### `Option` 与 `Result`

```java
// Java
User u = repo.find(id);
if (u == null) throw new NotFoundException();
int len = name != null ? name.length() : 0;
```

```rust
// Rust
let user: Option<User> = repo.find(id);
let name_len = user.as_ref().map(|u| u.name.len()).unwrap_or(0);

// ? 运算符传播错误
fn load(id: Uuid) -> Result<User, AppError> {
    let user = repo::find(id)?; // Err(AppError) 直接提前返回
    Ok(user)
}
```

自定义错误枚举与 `thiserror`：

```rust
#[derive(Debug, thiserror::Error)]
enum AppError {
    #[error("参数校验失败")]
    Validation(#[from] ValidationErrors),
    #[error("{message}")]
    Conflict { code: &'static str, message: String },
    #[error("数据库操作失败")]
    Database(#[from] sqlx::Error),
}
```

`match` 穷尽性：编译器强制处理所有枚举变体，新增变体时所有未覆盖位置编译报错（类似 Java 21 的 sealed + switch 模式匹配，但更早且更彻底）。

### 结构体、方法与 Trait

```go
// Go：隐式接口 + 方法接收者
type Speaker interface { Speak() string }
type Dog struct { Name string }
func (d Dog) Speak() string { return "woof " + d.Name }
```

```rust
// Rust：显式 impl（可以有多个 trait impl，包括为外部类型实现本地 trait）
struct Dog { name: String }

trait Speaker { fn speak(&self) -> String; }

impl Speaker for Dog {
    fn speak(&self) -> String { format!("woof {}", self.name) }
}

fn announce(s: &impl Speaker) { println!("{}", s.speak()); } // 静态分发
fn announce_dyn(s: &dyn Speaker) { println!("{}", s.speak()); } // 动态分发（虚表）
```

| 概念 | C++ | Go | Java | Rust |
|---|---|---|---|---|
| 抽象 | 纯虚基类 / concepts | interface（隐式实现） | interface（显式 implements） | trait（显式 impl，可为外部类型实现本地 trait） |
| 泛型 | 模板（实例化） | 1.18+ 泛型（GC shape 单态化变体） | 类型擦除（装箱） | 单态化泛型 + `dyn Trait` 对象安全 |
| 特化 | 模板特化 | 无 | 无 | 无（通过 blanket impl/辅助 trait 组合） |
| 构造/初始化 | 构造函数 | 零值 + 结构体字面量 | 构造器 + new | 结构体字面量 + `new` 惯例；无重载 |
| 方法重载 | 支持 | 不支持 | 支持 | 不支持（用不同名/trait/泛型） |
| 继承 | 支持多继承 | 无继承，组合 | 单继承 + 接口 | 无继承，组合 + trait 默认方法 |
| 析构/清理 | 析构函数 | `defer` | `try-with-resources`/`finalize` | `Drop::drop`（作用域结束确定执行） |

### 集合与迭代器

```rust
let mut v: Vec<i32> = vec![1, 2, 3];
v.push(4);
let evens: Vec<i32> = v.iter().copied().filter(|n| n % 2 == 0).collect();

let mut map = std::collections::HashMap::new();
map.insert("rust", 1);
if let Some(count) = map.get_mut("rust") { *count += 1; }
```

- Rust 的 `Vec`/`HashMap` 默认使用可被 DoS 的哈希？`HashMap` 默认 SipHash（抗哈希碰撞），高性能场景可换 `ahash`/`fxhash`；
- 迭代器适配器是惰性的，`collect`/`for` 时才执行；链式代码编译后通常与手写循环等价；
- 索引越界会 panic，优先使用 `.get(i)` 或迭代器。

## G.3 并发与异步

| 主题 | C++ | Go | Java | Rust |
|---|---|---|---|---|
| 线程 | `std::thread` | `go func()`（goroutine） | `Thread` / 虚拟线程（21+） | `std::thread` / `tokio::spawn`（任务） |
| 共享状态 | `std::mutex` + 手动加锁 | `sync.Mutex`/`RWMutex` | `synchronized`/`ReentrantLock` | `Arc<Mutex<T>>` / `Arc<RwLock<T>>`，锁与数据绑定 |
| 数据竞争 | UB，靠工具检查 | race detector 运行时发现 | 无 UB，但结果可能错 | `Send`/`Sync` 编译期拒绝（`Rc` 不能跨线程） |
| 消息传递 | 手写队列/条件变量 | channel（CSP 哲学） | `BlockingQueue` | `tokio::sync::mpsc` / `oneshot` / `broadcast` / `watch` |
| 异步模型 | 回调 / 协程库 / `std::future`（无运行时） | 调度器内置（GMP） | 虚拟线程（阻塞式写法） | `async fn` + `.await` + 运行时（Tokio） |
| 取消 | 手动标志 | `context.Context` | `Future.cancel` / 中断 | `CancellationToken` / drop Future（取消是协作式） |
| 阻塞操作 | 线程池 | 新起 goroutine 或线程池 | 虚拟线程友好 | 必须 `spawn_blocking` 或用异步 I/O 库，不能阻塞工作线程 |

Go 与 Rust 的典型差异：

```go
// Go：一个 goroutine 一个请求，可以放心写阻塞 I/O 和 for-select
go func() { time.Sleep(1 * time.Second); fmt.Println("done") }()
```

```rust
// Rust：异步函数是状态机，.await 让出执行权；阻塞调用要用 spawn_blocking
tokio::spawn(async {
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    println!("done");
});
// Argon2 这类 CPU 密集操作：
let hash = tokio::task::spawn_blocking(move || hash_password_blocking(pw)).await??;
```

共享状态的推荐写法：

```rust
let state = Arc::new(AppState { /* db: PgPool, redis: ConnectionManager, config */ });
let s2 = state.clone();            // 只克隆 Arc 指针，廉价
tokio::spawn(async move { use_state(s2).await; });
```

`tokio::sync::Mutex` 与 `std::sync::Mutex`：前者可在 `.await` 期间持有（但通常仍建议缩小临界区），后者不能跨 `.await` 持有（Future 不 `Send`）。读多写少用 `RwLock`；无共享可变状态就不需要锁。

## G.4 工程、构建与依赖

| 主题 | C++ | Go | Java | Rust |
|---|---|---|---|---|
| 构建工具 | CMake/Make/Bazel | `go build`/`go test` | Maven/Gradle | `cargo build`/`cargo test` |
| 依赖声明 | vcpkg/Conan submodule 等 | `go.mod` + `go.sum` | `pom.xml`/`build.gradle` + lock | `Cargo.toml` + `Cargo.lock` |
| 包仓库 | 无统一官方 | proxy.golang.org | Maven Central | crates.io |
| 模块/包 | namespace/头文件/模块 | package（目录） | package（目录） | `mod`（文件/目录）+ crate（库/二进制） |
| 多包仓库 | 多仓库/子模块 | go.work | 多模块 Maven | Cargo workspace（本书 `code/`） |
| 测试框架 | GoogleTest/Catch2 | 内置 `testing` | JUnit | 内置 `#[test]` + 集成测试目录 |
| 文档测试 | 无 | Example 函数 | 无 | `///` 文档注释中的代码块会被编译/运行（`cargo test`） |
| 格式化 | clang-format | gofmt（强制） | spotless 等 | `rustfmt`（`cargo fmt`） |
| Lint | clang-tidy | `go vet`/staticcheck | SpotBugs/Checkstyle | `clippy`（`cargo clippy`） |
| 条件编译 | `#ifdef` | build tags | profiles | `cfg`/feature flags（Cargo features） |

Cargo 速查：

```bash
cargo new --lib mylib          # 新建库
cargo add serde --features derive
cargo check                    # 快速类型检查（不生成可执行文件）
cargo build --release          # 优化构建（lto=thin, codegen-units=1, strip）
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo fmt --all -- --check
cargo tree -d                  # 查看重复依赖
cargo doc --open               # 生成文档
```

特性（feature）与条件编译：

```toml
[dependencies]
tokio = { version = "1", features = ["rt-multi-thread", "macros", "time"] }
```

```rust
#[cfg(test)]
mod tests { /* 仅测试构建包含 */ }
```

## G.5 常见后端任务对照

| 任务 | C++ 常见选择 | Go | Java | Rust（本书） |
|---|---|---|---|---|
| HTTP 框架 | Drogon / Boost.Beast / Crow | net/http、Gin、Chi | Spring Boot、Micronaut、Javalin | axum（+ tower / tower-http） |
| 异步运行时 | Boost.Asio / Seastar | 内置调度器 | Loom / 虚拟线程 | Tokio |
| JSON | nlohmann/json、simdjson | encoding/json | Jackson / Gson | serde + serde_json |
| 校验 | 手写/库 | validator 库 | Bean Validation | validator（`#[derive(Validate)]`） |
| 数据库 | libpqxx / ODB / sqlpp11 | database/sql + pgx | JDBC + JPA/MyBatis | sqlx（异步、编译期可选检查）+ PostgreSQL |
| 缓存 | redis-plus-plus | go-redis | Lettuce/Jedis | redis（`ConnectionManager`） |
| JWT | jwt-cpp | golang-jwt | jjwt / Nimbus | jsonwebtoken |
| 密码哈希 | libsodium/Argon2 绑定 | bcrypt/argon2 库 | Spring Security Crypto / BouncyCastle | argon2 |
| 配置 | 自研/Boost.Program_options | viper/envconfig | Spring Config | config + dotenvy |
| 日志/追踪 | spdlog / OpenTelemetry C++ | zap/slog + OTel | Logback + Micrometer/OTel | tracing + tracing-subscriber + OpenTelemetry |
| 指标 | prometheus-cpp | client_golang | Micrometer + Prometheus | prometheus + `/metrics` |
| OpenAPI | 手写/生成器 | swaggo | springdoc-openapi | utoipa + utoipa-swagger-ui |
| 测试隔离 | 手工容器/事务回滚 | testcontainers-go | Testcontainers/JUnit | `#[sqlx::test]` + 集成测试 |
| 属性测试 | RapidCheck | gopter | jqwik | proptest |
| 基准测试 | Google Benchmark | `testing.B` | JMH | criterion |

## G.6 易错点对照（从其他语言带过来的习惯）

| 习惯来源 | 常见写法 | 在 Rust 中的问题 | 推荐写法 |
|---|---|---|---|
| Java/C++ | 到处 `clone()` / 拷贝构造 | 性能损失、掩盖所有权设计问题 | 先尝试借用 `&T`；确实需要独立所有权才 `clone` |
| C++ | 用引用/指针返回内部数据并长期保存 | 生命周期不匹配编译失败 | 返回拥有的值，或让借用生命周期清晰受限（结构体存索引/id 而非引用） |
| Java | 用 `null` 表示缺失 | 编译不通过 | `Option<T>` + `?` / `unwrap_or` / `if let` |
| Java | 用异常做流程控制 | Rust 无异常；panic 不适合业务错误 | `Result<T, E>` 与 `?`；`AppError` 实现 `IntoResponse` |
| Go | `if err != nil { return }` 层层重复 | 可以写，但冗长 | `?` + `thiserror` + 在边界统一转换 |
| Go | 共享变量随意读写 + Mutex | 编译期要求 `Arc<Mutex<T>>` | 优先消息传递或缩小锁范围；读多写少用 `RwLock` |
| C++ | 在异步上下文直接调用 CPU 密集/阻塞函数 | 阻塞整个运行时线程 | `tokio::task::spawn_blocking` |
| Java | 在 `async` 函数里跨 `.await` 持锁 | `Future` 非 `Send` 编译错误 | 缩小 guard 作用域或换 `tokio::sync::Mutex` 并注意 |
| C++ | 用 `i++` 当表达式赋值 | Rust 中 `i++` 不是表达式（且无自增语句惯例） | `i += 1;` |
| C++/Java | 隐式数值转换（int→long、double） | 拒绝隐式转换 | 显式 `as` / `i64::from` / `TryFrom` |
| C++ | 字符串可随意索引字符 | `String` 是 UTF-8，`s[i]` 不是第 i 个字符 | `s.chars().nth(i)` / 按字节用 `as_bytes()`；切片 `&s[a..b]` 需在字符边界 |
| Java | 用 `==` 比较字符串 | Rust 中 `==` 做值比较，正确；但 `String` 与 `&str` 类型不同 | 函数参数优先 `&str`，拥有时用 `String` |
| Go | nil map 读取零值、写入 panic | Rust 的 `HashMap` 读取返回 `Option` | `map.get(&k)` + `unwrap_or`；用 `entry` API 更新 |
| C++ | 用宏做重复代码 | 宏不参与类型检查、难调试 | 泛型 + trait + 声明宏/派生宏；避免业务逻辑宏 |
| C++/Go | switch 不要求覆盖所有分支 | Rust `match` 要求穷尽 | 善用 `_ => ...` 或 `#[non_exhaustive]` |
| Java | 方法重载区分类型 | Rust 不支持重载 | 命名区分（`get`/`get_or_none`）或使用泛型/trait |
| 任意 | 全局可变单例 | `static mut` 在 2024 edition 被限制/unsafe | `OnceLock`/`LazyLock` + 不可变内部；应用状态用 `Arc<AppState>` 注入 |
| Java | `try-with-resources` / Go `defer` | 确实有 `Drop`，但不要滥用 Drop 做业务副作用 | 事务用显式 `tx.commit()`；锁用 guard 作用域 |
| 任意 | 相信编译器会做尾调用/内联优化来消除抽象 | Rust 抽象零成本是设计目标，但 `dyn`/克隆/分配仍有代价 | 基准（criterion + `black_box`）验证关键路径，别凭感觉优化 |

## G.7 从本书章节快速映射

| 你熟悉的概念 | 对应本书章节 |
|---|---|
| 智能指针 / RAII / 移动语义 | 第 2、3 章（所有权、借用、`Box`/`Rc`/`Arc`/`RefCell`） |
| 虚函数 / 接口 / 模板 | 第 4、5 章（Trait、泛型、单态化、`dyn Trait`） |
| 线程 / channel / 异步 I/O | 第 6、9 章（`std::thread`、通道、Future、Tokio） |
| 中间件 / 管道 / 拦截器 | 第 10 章（Tower `Service`/`Layer`）+ 第 19、20、22、26 章 |
| Spring MVC / Gin 路由 | 第 7、8 章（axum Router、提取器、响应） |
| 分层架构 / 依赖注入 | 第 11 章（`AppState`、`config`、模块分层 handler/service/repo） |
| JDBC / ORM / MyBatis | 第 12~17 章（sqlx 查询、事务、锁、模块业务）+ 附录 C |
| Redis 客户端 / 缓存设计 | 第 14、18~20 章（刷新令牌、缓存三防、限流、幂等） |
| Spring Security / 网关鉴权 | 第 13、14、26 章（Argon2、JWT、RBAC、安全加固） |
| 日志/监控/链路追踪 | 第 22 章（tracing、Prometheus、OTel、Jaeger） |
| 定时任务 / Quartz / cron | 第 23 章（Tokio interval、咨询锁、统计聚合） |
| JUnit / Testcontainers / JMH | 第 24、25 章（`#[sqlx::test]`、proptest、criterion、压测） |
| Docker / CI / K8s | 第 27、28 章（多阶段构建、Compose、K8s、GitHub Actions、Dependabot） |
| 微服务拆分 / 事件驱动 | 第 29 章（模块化单体、Outbox 模式、演进路线） |

## G.8 一页速查：把一段 Go/Java/C++ 写成惯用 Rust

```rust
// 一个典型的“服务层”函数：校验输入 → 开事务 → 加锁 → 查依赖 → 写库 → 提交 → 失效缓存
pub async fn borrow_book(
    state: &AppState,
    user_id: Uuid,
    payload: BorrowRequest,
) -> Result<LoanResponse, AppError> {
    let mut tx = state.db.begin().await?;                 // RAII：未 commit 则 drop 自动回滚
    repo::lock_user(&mut tx, user_id).await?;             // 咨询锁：用户级串行化

    if !repo::book_exists(&mut tx, payload.book_id).await? {
        return Err(AppError::NotFound(format!("图书 {} 不存在", payload.book_id)));
    }
    let Some(copy_id) = repo::pick_available_copy(&mut tx, payload.book_id).await? else {
        return Err(AppError::conflict("NO_AVAILABLE_COPY", "暂无可借副本"));
    };

    let loan_id = Uuid::now_v7();
    repo::insert_loan(&mut tx, loan_id, user_id, payload.book_id, copy_id).await?;
    let record = repo::find_record(&mut tx, loan_id).await?
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("刚创建的借阅丢失")))?;

    tx.commit().await?;                                   // 显式提交
    cache::invalidate_book(&state.redis, payload.book_id).await;
    Ok(LoanResponse::from_record(record, /* ... */))
}
```

记住三句话：

1. **默认不可变、默认移动**——想改加 `mut`，想保留原值加 `clone()`，想只读传 `&`；
2. **可失败就返回 `Result`，可能为空就用 `Option`**——用 `?` 和 `match`/`if let` 处理，不在业务代码里 `unwrap()`；
3. **让编译器当盟友**——`Send`/`Sync`、借用检查、穷尽匹配报错通常指向真实的设计问题，先理解报错再动手改代码。
