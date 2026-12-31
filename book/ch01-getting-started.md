# 第 1 章 导读、环境与 Cargo

> **本章目标**
>
> - 弄清楚 Rust 做后端的优势与代价，以及 axum 技术栈由哪些组件构成
> - 了解本书的路线图与主线项目 BookHub
> - 安装并验证 Rust 工具链，掌握 Cargo 的工程模型与常用命令
> - 亲手运行第一个带测试的 Rust 项目

本章对应代码：`code/snippets/ch01-hello/`（tag `ch01`）。

---

## 1.1 为什么用 Rust 做后端

先给结论：**Rust 适合对性能、资源占用、稳定性和正确性有较高要求的后端服务**。它并不是所有场景的默认答案，下面的对比帮助你判断什么时候值得用。

### 1.1.1 优势

**1. 性能接近 C++，且没有 GC 停顿**

Rust 没有垃圾回收器，内存通过所有权系统在编译期确定释放时机。对延迟敏感的服务（网关、交易、实时 API）来说，这意味着没有不可预测的 Stop-The-World 停顿，内存占用也通常显著低于带 GC 的运行时。异步运行时 Tokio 在同类基准中常年处于第一梯队。

**2. 内存安全与线程安全由编译器保证**

空指针解引用、释放后使用（use-after-free）、缓冲区溢出、数据竞争——这些 C/C++ 后端里最常见、也最危险的安全漏洞，在安全 Rust 中会被编译器直接拒绝。Rust 的 `Send`/`Sync` 标记 trait 会在编译期阻止数据竞争，这是它与 C++ 最本质的差异之一。

**3. 类型系统与错误处理**

- 枚举是代数数据类型，配合穷尽检查的 `match`，让“不可能的状态”难以出现；
- `Result<T, E>` 与 `Option<T>` 把错误和缺失写进类型签名，强制调用者处理；
- trait 提供零成本的抽象：静态分发时单态化，没有虚函数调用开销。

**4. 工具链体验统一**

`rustup`、`cargo`、`rustfmt`、`clippy`、内置测试与文档生成，一套工具解决构建、依赖、测试、格式化、静态检查、文档。对比 C++ 需要拼装 CMake + 包管理器 + gtest + clang-tidy + clang-format，工程体验的差距非常明显。

**5. 生态已经成熟**

Tokio、axum、SQLx、Serde、Tower、Tracing、utoipa 等组件覆盖了 Web 服务从网络、序列化、数据库到可观测性的完整链路，本书使用的正是这套主流组合。

### 1.1.2 代价与取舍

- **学习曲线**：所有权、借用、生命周期需要时间建立心智模型。对有 C++ 经验的读者，最大的障碍往往不是语法，而是“把以前靠纪律保证的事情交给编译器检查”。
- **编译时间**：过程宏、泛型单态化会拉长编译时间；工程上可用增量编译、`sccache`、拆分 crate 等方式缓解（第 25 章会讨论编译 profile）。
- **异步复杂度**：`async/await` 本身不难，但“在 await 期间持有锁”“阻塞函数放进异步运行时”这类陷阱需要经验（第 9 章专门处理）。
- **生态与团队**：相比 Java/Go 生态，Rust 的库更年轻，部分场景需要自己封装或接受更早期版本；招人和团队熟悉度也是现实成本。

> **提示**：不要因为“Rust 更酷”而选择它。如果你的服务是 I/O 密集、业务 CRUD 为主、团队没有 Rust 经验，Go/Java 可能更快交付。但如果你的瓶颈在资源成本、延迟尾分布，或者你来自 C++ 且长期被内存/并发缺陷折磨，Rust 的收益会非常实在。

---

## 1.2 axum 技术栈全景

axum 是 Tokio 官方维护的 Web 框架，它最有特色的设计是**不自造抽象，直接基于 Tower 生态**：一个 axum 应用本质上是若干 `tower::Service` 的组合。

全书用到的核心组件：

| 层次 | 组件 | 作用 |
|---|---|---|
| 异步运行时 | `tokio` | 任务调度、网络 IO、定时器、channel、信号处理 |
| Web 框架 | `axum` | 路由、提取器、响应、中间件挂载 |
| 中间件抽象 | `tower` / `tower-http` | Service/Layer 模型；CORS、压缩、超时、请求 ID、静态文件等 |
| 序列化 | `serde` / `serde_json` | JSON 请求/响应、配置反序列化 |
| 数据校验 | `validator` | 请求 DTO 校验 |
| 数据库 | `sqlx` + PostgreSQL | 异步 SQL、连接池、迁移、编译期查询检查 |
| 缓存 | `redis` + Redis | 会话/刷新令牌、缓存、限流、幂等键 |
| 认证 | `jsonwebtoken` / `argon2` | JWT 签发校验、密码哈希 |
| 错误处理 | `thiserror` / `anyhow` | 领域错误与应用层上下文 |
| 可观测性 | `tracing` / Prometheus / OpenTelemetry | 结构化日志、指标、链路追踪 |
| 接口文档 | `utoipa` + Swagger UI | OpenAPI 描述与在线调试 |

一次请求大致经过这样的路径：

```text
TCP 连接
  └─ hyper（HTTP 协议实现，tokio 驱动）
       └─ Tower 层栈（请求 ID → 日志 → 超时 → 限流 → CORS → 压缩…）
            └─ axum Router（路径匹配 → 方法路由 → 嵌套路由）
                 └─ 提取器（State / Path / Query / Json / AuthUser…）
                      └─ Handler（业务入口）
                           └─ Service → Repository → PostgreSQL / Redis
                 └─ 响应（IntoResponse：JSON / 状态码 / 错误信封）
```

这张图会在后续章节被反复填实，现在只要记住每层的大致职责即可。

---

## 1.3 本书路线图与阅读路径

全书共 29 章，分六部分：

1. **Rust 语言基础（ch01–ch06）**：所有权、借用、类型系统、trait、错误处理、并发与异步入门，全程与 C++ 对照。
2. **走进 Axum（ch07–ch10）**：第一个服务、路由与提取器、异步与 Tokio、Tower 中间件。
3. **工程奠基与核心业务（ch11–ch17）**：配置/日志/错误、SQLx、用户与鉴权、图书目录、借阅事务与并发、评论与预约。
4. **生产级能力（ch18–ch23）**：Redis 缓存、限流/审计中间件、API 规范与幂等、OpenAPI、可观测性、后台任务。
5. **质量、性能与安全（ch24–ch26）**：测试策略、压测与优化、安全加固。
6. **交付与演进（ch27–ch29）**：容器化部署、CI/CD、架构演进。

**主线项目 BookHub** 是一个图书借阅系统：读者可以注册登录、搜索图书、借阅与归还实体副本、预约、写评论；管理员管理图书、作者、分类、副本入库，并能查看审计日志与统计。项目从第 8 章搭起骨架，之后每章增加一块真实功能，第 27 章完成容器化部署。

阅读路径建议：

| 你的背景 | 建议路径 |
|---|---|
| 其他语言熟练，没写过 Rust | 按顺序从第 1 章开始 |
| 写过 Rust 小项目 | 跳过第一部分，从第 7 章开始 |
| 用过 axum/tokio | 第 11 章起读，第一部分查附录 G 对照表 |
| 想先看架构 | 读第 11 章的分层约定与第 29 章的演进总结 |

---

## 1.4 安装工具链

### 1.4.1 rustup 与基础组件

Rust 通过 `rustup` 管理工具链：

```bash
# 安装 rustup（已装可跳过）
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# 确认版本，本书验证版本为 1.101.0
rustc --version
cargo --version

# 安装格式化与静态检查组件（通常随默认工具链附带）
rustup component add rustfmt clippy
```

仓库根目录提供了 `rust-toolchain.toml`：

```toml
[toolchain]
channel = "stable"
components = ["rustfmt", "clippy"]
```

进入仓库后，rustup 会自动切换到该文件指定的工具链与组件，团队成员无需手动对齐。

> **提示**：网络受限时，可以配置 Cargo 镜像（如 rsproxy、中科大镜像），在 `~/.cargo/config.toml` 中设置 `source.crates-io.replace-with`。这只影响依赖下载速度，不改变本书任何内容。

### 1.4.2 常用辅助工具

不是立刻全部需要，用到时再装即可：

| 工具 | 用途 | 安装 |
|---|---|---|
| `cargo-watch` 或 `bacon` | 文件变动自动重新编译/测试 | `cargo install cargo-watch` |
| `sqlx-cli` | 创建数据库、执行迁移、准备离线查询数据 | `cargo install sqlx-cli --no-default-features -F postgres,rustls` |
| `cargo-nextest` | 更快的测试运行器 | `cargo install cargo-nextest` |
| `cargo-llvm-cov` | 测试覆盖率 | `cargo install cargo-llvm-cov` |
| `cargo-audit` / `cargo-deny` | 依赖漏洞与许可证审计 | `cargo install cargo-audit cargo-deny` |
| Docker + Docker Compose | 启动 PostgreSQL、Redis 等基础设施 | 见 Docker 官方文档 |

---

## 1.5 Cargo 工程模型

### 1.5.1 package、crate 与 module

三个容易混淆的概念：

- **package**：一个 `Cargo.toml` 定义的项目单元，可以包含零个或一个 library crate，以及任意多个 binary crate。
- **crate**：Rust 的编译单元。`src/lib.rs` 是 library crate 的根，`src/main.rs` 是 binary crate 的根；每个 `examples/`、`tests/` 下的文件也各自是一个 crate。
- **module**：crate 内部的命名空间与可见性边界，用 `mod` 声明，可以分布在多个文件里（第 6 章详解）。

`ch01-hello` 的结构就是一个典型 package：

```text
ch01-hello/
├── Cargo.toml          # package 定义
├── src/
│   ├── lib.rs          # library crate 根（可被其他 crate 复用、可写单元测试）
│   └── main.rs         # binary crate 根（生成可执行文件）
└── tests/
    └── cli.rs          # 集成测试：独立 crate，只能使用公开 API 与二进制
```

### 1.5.2 Cargo.toml

```toml
[package]
name = "ch01-hello"          # 包名；生成的库名把连字符换成下划线：ch01_hello
version = "0.1.0"            # 语义化版本，也是依赖解析的依据
edition = "2024"             # Rust 版次（不是编译器版本）
rust-version = "1.85"        # 支持的最低 Rust 版本（MSRV）

[dependencies]
# 运行时依赖，例如：
# serde = { version = "1", features = ["derive"] }

[dev-dependencies]
# 仅测试、示例、基准使用的依赖
```

几个关键点：

- **依赖版本**采用语义化版本要求，`"1"` 等价于 `"^1"`，即 `>=1.0.0, <2.0.0`。首次解析出的精确版本记录在 `Cargo.lock` 中，**应用项目应当提交 `Cargo.lock` 以保证可复现构建**。
- **feature** 是条件编译开关。例如 `tokio` 的 `full` 会打开所有功能，而本书主项目按需开启 `rt-multi-thread`、`macros`、`sync`、`time` 等，以控制编译时间和二进制体积。feature 是**可加的**（additive），开启者不应该破坏已有功能，这也是避免 `cargo test --workspace` 出现“单独测通过、合起来挂”的关键（详见第 6 章与第 29 章）。
- **edition** 控制语言特性与规则集合。Edition 2024 在 `async` 闭包、`if let` 临时变量作用域等方面有变化，本书统一使用 Edition 2024。

### 1.5.3 常用命令

| 命令 | 作用 |
|---|---|
| `cargo new <name>` / `cargo new --lib <name>` | 创建二进制 / 库项目 |
| `cargo build` / `cargo build --release` | 调试 / 发布构建 |
| `cargo run -p <crate> -- <args>` | 构建并运行指定成员 |
| `cargo test -p <crate>` | 运行单元测试、集成测试、文档测试 |
| `cargo check` | 只做类型检查，速度最快，适合保存即运行 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 静态检查，并把警告视为错误 |
| `cargo fmt --all` | 按约定格式化 |
| `cargo add <crate>` / `cargo remove <crate>` | 修改依赖并自动选择当前版本 |
| `cargo doc --open` | 生成并打开项目与依赖的文档 |
| `cargo tree` | 查看依赖树 |
| `cargo clean` | 清理 `target/` |

### 1.5.4 测试写在哪里

Rust 把测试作为语言的一等公民，三种测试形式都可以用 `cargo test` 运行：

1. **单元测试**：写在源码文件里的 `#[cfg(test)] mod tests { ... }`，可以访问私有项，适合测试内部实现。
2. **集成测试**：放在 `tests/` 目录，每个文件是独立 crate，只能调用公开 API，适合从使用者的角度测试。
3. **文档测试**：写在文档注释 `///` 或 `//!` 中的代码块，`cargo test` 会编译并运行它们。更有意思的是，标注 ` ```compile_fail ` 的代码块只有**编译失败**才算通过——本书第一部分的“错误代码示例”全都靠它验证，不会出现书里写的报错文字和真实编译器对不上的情况。

> **C++ 对照专栏**
>
> | 关注点 | C++ 常见方案 | Rust / Cargo |
> |---|---|---|
> | 构建脚本 | CMake / Bazel / Makefile | `Cargo.toml`，无需手写构建脚本 |
> | 依赖管理 | vcpkg / Conan + 系统包 | crates.io + `Cargo.toml` + `Cargo.lock` |
> | 头文件与声明 | `.h` / `.hpp` + include 路径 + include guard | 无头文件；`mod`/`use`，声明与实现可同文件 |
> | 链接 | 链接器顺序、ABI、ODR | 编译器统一管理，无链接顺序问题 |
> | 测试 | GoogleTest / Catch2 单独集成 | 内置 `#[test]`、集成测试、文档测试 |
> | 格式化/静态检查 | clang-format + clang-tidy（需配置） | `cargo fmt` + `cargo clippy` 一条命令 |
> | 包边界 | 静态/动态库 + 头文件暴露 | 每个 crate 明确的公开 API（`pub`） |
>
> 一句话：Cargo 把构建、依赖、测试、文档、格式化、静态检查收拢成一套约定优于配置的工具链。你会怀念 CMake 的地方会少很多。

---

## 1.6 第一个项目：ch01-hello 逐行解读

`code/snippets/ch01-hello/src/lib.rs`：

```rust
//! # ch01-hello
//!
//! 第 1 章的示例库：演示 package、library crate、模块与测试之间的关系。

/// 生成一句问候语；空白输入会回退为问候“世界”。
///
/// # Examples
///
/// ```
/// assert_eq!(ch01_hello::greet("Rust"), "你好，Rust！");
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
}
```

逐点说明：

- `//!` 是内部文档注释，描述所在模块/crate，会被 `cargo doc` 渲染。
- `pub fn greet(name: &str) -> String`：`&str` 是**借用的字符串切片**（不拥有数据），`String` 是**拥有所有权、可增长的堆字符串**。两者的区别是第 2 章的重头戏。
- `name.trim()` 返回借用原字符串的切片；`if` 是表达式，两个分支必须同类型（这里都是 `&str`），所以可以赋给 `who`。
- `format!("你好，{who}！")` 创建新的 `String` 并返回——所有权从函数内部移交给调用者。
- `#[cfg(test)] mod tests` 只在 `cargo test` 时编译；`use super::*` 引入父模块的全部项（包括私有函数），因此可以测试 `greet`。
- 文档注释中的代码块是文档测试，`cargo test` 会编译运行它。

`src/main.rs` 是二进制入口：

```rust
use ch01_hello::greet;

fn main() {
    let name = std::env::args().nth(1).unwrap_or_else(|| "Rust".to_string());
    println!("{}", greet(&name));
}
```

- `use ch01_hello::greet;` 引用同包 library crate 的公开函数。
- `std::env::args()` 产生命令行参数的迭代器；`nth(1)` 取第一个参数（第 0 个是程序名），返回 `Option<String>`。
- `unwrap_or_else(|| "Rust".to_string())`：有值就取出，没有就执行闭包生成默认值，避免了 `unwrap` 在无参数时 panic。
- `greet(&name)` 传入 `&String`，自动解引用强制转换（deref coercion）为 `&str`。

`tests/cli.rs` 是集成测试，通过 `env!("CARGO_BIN_EXE_ch01-hello")` 拿到可执行文件路径，启动子进程验证输出：

```rust
use std::process::Command;

#[test]
fn binary_prints_greeting_for_argument() {
    let exe = env!("CARGO_BIN_EXE_ch01-hello");
    let out = Command::new(exe).arg("Cargo").output().expect("运行 ch01-hello 失败");
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "你好，Cargo！");
}
```

动手运行：

```bash
cd code
cargo test -p ch01-hello
cargo run -p ch01-hello -- Rust
cargo run -p ch01-hello
```

你会看到 greeting 输出，并且 `cargo test` 报告了单元测试、集成测试与文档测试三类结果。

---

## 1.7 小结与练习

**小结**

- Rust 后端的核心卖点是性能、无 GC、内存与线程安全的编译期保证，以及统一的 Cargo 工具链；代价是学习曲线、编译时间与生态成熟度。
- axum 技术栈 = Tokio 运行时 + axum 路由/提取器 + Tower 中间件 + Serde/SQLx/Redis/Tracing 等组件。
- Cargo 里 package 包含 crate，crate 包含 module；`Cargo.lock` 保证可复现构建；`cargo test` 同时运行单元测试、集成测试和文档测试。
- 文档测试里的 `compile_fail` 块是本书验证编译错误示例的方式。

**练习**

1. 在 `ch01-hello` 的 `greet` 基础上增加 `pub fn greet_all(names: &[&str]) -> Vec<String>`，并为空切片与多个名字各写一个测试。
2. 运行 `cargo doc -p ch01-hello --open`，观察 `greet` 的文档和示例是如何从源码注释生成的。
3. 用 `cargo add` 给 `ch01-hello` 添加一个轻量依赖（例如 `itoa`），在 `main.rs` 中用它把命令行参数解析出的数字格式化输出，然后查看 `Cargo.toml` 与 `Cargo.lock` 的变化。

下一章我们进入 Rust 最核心的部分：所有权。
