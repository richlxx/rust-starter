# 附录 F 术语表

按领域分组，给出中文、英文与简明解释。英文术语在本书正文、源码注释与官方文档中高频出现，统一对照便于查阅。

## F.1 Rust 语言

| 中文 | 英文 | 解释 |
|---|---|---|
| 所有权 | Ownership | Rust 的核心资源管理规则：每个值有唯一所有者，所有者离开作用域时值被自动释放（drop），无需 GC。 |
| 移动 | Move | 默认赋值/传参转移所有权；原变量失效（编译期检查）。 |
| 复制 | Copy | 实现了 `Copy` 的简单类型（整数、布尔、`&T` 等）按位拷贝，原变量仍可用。 |
| 克隆 | Clone | 显式深拷贝，需要 `.clone()` 或派生 `Clone`。 |
| 借用 | Borrowing | 通过 `&T`（共享借用）或 `&mut T`（可变借用）临时使用值而不转移所有权。 |
| 借用检查器 | Borrow Checker | 编译器阶段，验证引用生命周期、别名与可变性规则（同一时刻要么多个 `&T`，要么一个 `&mut T`）。 |
| 生命周期 | Lifetime | 标注引用有效范围的编译期概念（`'a`），不产生运行时开销。 |
| 悬垂引用 | Dangling Reference | 指向已释放内存的引用；Rust 在编译期禁止。 |
| 智能指针 | Smart Pointer | 实现 `Deref`/`Drop` 的指针类型：`Box<T>`、`Rc<T>`、`Arc<T>`、`RefCell<T>`、`Mutex<T>` 等。 |
| 内部可变性 | Interior Mutability | 通过 `Cell`/`RefCell`/`Mutex`/`RwLock` 在共享引用下修改数据。 |
| 结构体 | Struct | 自定义复合类型（字段结构、元组结构、单元结构）。 |
| 枚举 | Enum | 各变体可携带不同数据的和类型（代数数据类型），Rust 的枚举远强于 C++/Java 的 enum。 |
| 模式匹配 | Pattern Matching | `match` / `if let` / `let else` 解构枚举、结构体、元组、引用并做穷尽性检查。 |
| Trait | Trait | 行为契约（类似接口/概念），支持默认方法、关联类型、泛型约束与静态分发/动态分发。 |
| 泛型 | Generics | 参数化类型与函数，编译期单态化（零成本抽象）或通过 `dyn Trait` 动态分发。 |
| 单态化 | Monomorphization | 编译器为每个具体泛型参数生成专门代码，带来性能与代码体积的权衡。 |
| 关联类型 | Associated Type | Trait 中声明的类型占位（如 `Iterator::Item`），每个实现指定一次。 |
| 接口对象 | Trait Object | `dyn Trait`，通过虚表动态分发；需对象安全（object safe）。 |
| 派生宏 | Derive Macro | `#[derive(Debug, Clone, Serialize, ...)]` 自动生成 trait 实现。 |
| 属性宏 | Attribute Macro | 形如 `#[utoipa::path(...)]`、`#[tokio::main]` 的编译期代码生成。 |
| 声明宏 | Declarative Macro | `macro_rules!` 按模式展开的宏（如 `vec!`、`json!`、`tracing::info!`）。 |
| `Result` | Result | 可恢复错误：`Ok(T)` / `Err(E)`；配合 `?` 传播。 |
| `Option` | Option | 可空值：`Some(T)` / `None`，替代空指针。 |
| `?` 运算符 | Try Operator | 遇 `Err` 提前返回并做 `From` 错误转换，遇 `None` 对 `Option` 提前返回。 |
| 恐慌 | Panic | 不可恢复错误，展开栈（默认）或中止进程；库代码应避免对用户输入 panic。 |
| `unsafe` | Unsafe Rust | 关闭部分安全检查的代码块，需自行保证不变式；本书业务代码不使用。 |
| 所有权借用规则 | Aliasing XOR Mutability | 共享不可变、可变不共享，是内存安全与无数据竞争的基础。 |
| `Send` / `Sync` | Send / Sync | 标记 trait：可安全跨线程转移所有权（`Send`）、可安全被多线程共享引用（`Sync`）。 |
| `Future` | Future | 异步计算的状态机 trait，需要执行器（Tokio）轮询驱动；`.await` 是语法糖。 |
| `Pin` | Pin | 保证值在内存中不被移动的包装，用于自引用 Future 等场景。 |
| 异步运行时 | Async Runtime | 提供任务调度、I/O 驱动、定时器的运行时，本书使用 Tokio。 |
| 工作窃取 | Work Stealing | Tokio 多线程运行时的任务调度策略，提高负载均衡。 |
| 通道 | Channel | 任务/线程间消息传递（`mpsc`/`oneshot`/`broadcast`/`watch`）。 |
| 闭包 | Closure | 可捕获环境的匿名函数，按 `Fn`/`FnMut`/`FnOnce` 分类。 |
| 迭代器 | Iterator | 惰性序列抽象，提供 `map`/`filter`/`collect` 等适配器，编译期优化为循环。 |
| RAII | RAII | 资源获取即初始化；Rust 用 `Drop` 实现确定性析构，文件/锁/事务离开作用域自动释放。 |
| Macro / Crate / Module | — | `crate` 是编译单元（库或二进制），`mod` 是模块，`pub` 控制可见性；`Cargo.toml` 声明包与依赖。 |
| MSRV | Minimum Supported Rust Version | 项目声明支持的最低 Rust 版本（本书 workspace 为 1.88）。 |
| let-chains | Let Chains | `if let Some(x) = a && condition` 的链式写法，Rust 1.88 稳定。 |

## F.2 Web、Axum 与中间件

| 中文 | 英文 | 解释 |
|---|---|---|
| 提取器 | Extractor | 从请求中提取类型化数据的 trait（`Path`、`Query`、`Json`、`State`、自定义 `AuthUser` 等）。 |
| 响应实现 | IntoResponse | 将业务结果转换为 HTTP 响应的 trait。 |
| 路由匹配 | Router / Routing | `matchit` 实现静态段优先于参数段；路径参数写作 `{id}`（axum 0.8 语法）。 |
| 处理器 | Handler | 满足 `Handler` trait 的异步函数，参数为提取器，返回 `impl IntoResponse`。 |
| 状态共享 | AppState | 通过 `State<AppState>` 注入的全局状态（配置、连接池、Redis 连接管理器等），内部以 `Arc` 克隆。 |
| 中间件 | Middleware | 包裹请求/响应的横切逻辑：`tower` 的 `Layer`/`Service` 或 `axum::middleware::from_fn`。 |
| 服务 | Service | 异步请求→响应的抽象（tower 核心 trait）。 |
| 分层 | Layer | 包装 Service 的组件，可叠加：超时、压缩、CORS、追踪、限流、幂等、审计等。 |
| `route_layer` 与 `layer` | route_layer vs layer | `route_layer` 只对匹配到的路由运行（可拿到 `MatchedPath`，404 不计数）；`layer` 对所有请求生效。 |
| JSON 信封 | Envelope | 统一响应结构；本书错误响应为 `{ "error": { code, message, details } }`，分页响应为 `{ items, total, page, page_size }`。 |
| 健康检查 | Health Probe | `/health/live`（存活）与 `/health/ready`（就绪，检查依赖）。 |
| 优雅停机 | Graceful Shutdown | 收到信号后停止接收新请求、等待在途请求与后台任务结束、刷新遥测缓冲。 |
| 幂等键 | Idempotency Key | 客户端提供的唯一键，使重试的写请求返回首次成功结果而不重复执行。 |
| 滑动窗口限流 | Sliding Window Rate Limit | 用 Redis ZSET + Lua 精确统计一个时间窗口内的请求数。 |
| CORS | Cross-Origin Resource Sharing | 浏览器跨域访问控制；服务端配置允许的源、方法、请求头与暴露头。 |
| CSP | Content Security Policy | 限制页面可加载资源来源的响应头；API 使用严格策略。 |
| HSTS | HTTP Strict Transport Security | 强制浏览器后续使用 HTTPS；仅生产启用。 |
| 追踪上下文 | Trace Context / `traceparent` | W3C 标准化的链路追踪传播头。 |

## F.3 数据库（PostgreSQL / SQLx）

| 中文 | 英文 | 解释 |
|---|---|---|
| 连接池 | Connection Pool | 复用数据库连接的池（sqlx `PgPool`），避免频繁建连开销。 |
| 事务 | Transaction | 一组原子 SQL 操作；`BEGIN`/`COMMIT`/`ROLLBACK`，sqlx 中 `tx.commit()` 显式提交，drop 默认回滚。 |
| 迁移 | Migration | 版本化的数据库结构变更脚本；本书位于 `migrations/`，sqlx 启动时校验校验和并执行。 |
| 事务隔离级别 | Isolation Level | PostgreSQL 默认 `READ COMMITTED`；更严格级别可能触发序列化失败需重试。 |
| 行锁 | Row Lock | `SELECT ... FOR UPDATE` 锁定行；`FOR UPDATE SKIP LOCKED` 跳过已被锁定的行，适合抢占任务/选副本。 |
| 咨询锁 | Advisory Lock | 应用自定义语义的 PostgreSQL 锁；`pg_advisory_xact_lock` 事务结束自动释放，`pg_try_advisory_xact_lock` 非阻塞尝试。 |
| 部分索引 | Partial Index | 带 `WHERE` 条件的索引，只覆盖满足条件的行（如未归还借阅、待取预约）。 |
| 部分唯一索引 | Partial Unique Index | 在子集上保证唯一（如一个副本只能有一条未归还借阅），是并发场景的最后防线。 |
| 唯一约束冲突 | Unique Violation (23505) | SQLSTATE 23505；业务层捕获后映射为 409 业务错误。 |
| 外键约束 | Foreign Key | 保证引用完整性；`RESTRICT`/`CASCADE`/`SET NULL` 决定删除行为。 |
| 检查约束 | CHECK Constraint | 列级/表级取值约束（状态枚举、评分范围等）。 |
| 索引 | Index | B-Tree、GIN、trigram（`pg_trgm`）等；用 `EXPLAIN (ANALYZE, BUFFERS)` 验证是否命中。 |
| 顺序扫描 | Sequential Scan | 全表扫描；大表上的顺序扫描通常是缺索引或查询不可用索引的信号。 |
| N+1 查询 | N+1 Query Problem | 列表查询逐条再查关联数据；用 JOIN/子查询/批量查询消除。 |
| 聚合 | Aggregate | `COUNT`/`SUM`/`AVG`/`GROUP BY`；注意 SQL 返回类型与 Rust 类型对齐（`COUNT(*)::int` 等）。 |
| 每日聚合 | Daily Rollup | 定时把业务表按天汇总写入 `daily_stats`，用 `INSERT ... ON CONFLICT DO UPDATE` 保证幂等。 |
| 冗余聚合 | Denormalized Aggregate | 为读性能在 `books` 上维护 `rating_sum`/`rating_count`，在同一事务内增量更新。 |
| UUID v7 | UUID v7 | 时间有序的 UUID，作为主键写入局部性好且不暴露自增 ID。 |
| Cache-Aside | Cache-Aside | 读时先查缓存、未命中查库回填；写时先更新库再删缓存。 |
| 缓存穿透 | Cache Penetration | 查询不存在的数据导致请求直达数据库；用负缓存（短 TTL 的 `null` 标记）防护。 |
| 缓存击穿 | Cache Breakdown | 热点 key 过期瞬间大量请求回源；用互斥重建锁（`SET NX PX`）+ 重读防护。 |
| 缓存雪崩 | Cache Avalanche | 大量 key 同时过期；用 TTL 随机抖动打散过期时间。 |
| 布隆过滤器 | Bloom Filter | 用少量内存判断“一定不存在/可能存在”的概率结构（第 18 章扩展思路）。 |
| 外箱模式 | Transactional Outbox | 在业务事务内写 outbox 表，再由中继任务投递消息，保证“业务提交与消息发送”原子性（第 29 章）。 |

## F.4 Redis 与认证安全

| 中文 | 英文 | 解释 |
|---|---|---|
| 缓存 | Cache | 本书用 Redis 存图书详情与热榜，带 TTL 与失效。 |
| Lua 脚本 | Lua Script | 在 Redis 服务端原子执行的脚本，用于限流滑动窗口等复合操作。 |
| 刷新令牌 | Refresh Token | 长效一次性令牌（Redis 存储映射），用于换取新的访问令牌对；刷新即轮换。 |
| 访问令牌 | Access Token | 短效 JWT，携带 `sub`/`role`/`exp` 等声明，由 `Authorization: Bearer` 提交。 |
| JWT | JSON Web Token | 自包含签名令牌；HS256 签名，服务端无状态校验。 |
| 声明 | Claims | JWT 负载字段：`sub`（用户 id）、`role`、`exp`、`iat`、`typ` 等。 |
| Argon2 | Argon2 | 抗 GPU 暴力破解的密码哈希算法（PHC 格式字符串存储），参数可调。 |
| 计时侧信道 | Timing Side Channel | 通过响应时间差异推断信息（如用户是否存在）；用固定占位哈希校验均衡耗时。 |
| RBAC | Role-Based Access Control | 基于角色的权限控制：`member` 与 `admin`。 |
| OWASP API Security Top 10 | — | API 安全风险清单（BOLA、认证失效、资源消耗、安全配置错误等），第 26 章逐项映射。 |
| 安全响应头 | Security Headers | `nosniff`、`X-Frame-Options`、`Referrer-Policy`、CSP、HSTS、`Permissions-Policy`。 |
| 依赖审计 | Dependency Audit | `cargo audit` 检查已知漏洞公告；`cargo deny` 检查许可证、来源、禁止项。 |
| 魔数校验 | Magic Number Check | 通过文件头字节（而非扩展名/Content-Type）判断图片类型。 |

## F.5 可观测性

| 中文 | 英文 | 解释 |
|---|---|---|
| 可观测性 | Observability | 通过日志、指标、追踪理解系统内部状态的能力。 |
| 结构化日志 | Structured Logging | 机器可解析的字段化日志（本书支持 Pretty 与 JSON 两种格式）。 |
| Span | Span | 一次操作的时间区间与上下文字段（如 `http_request` span 含 method/path/trace_id）。 |
| 追踪 | Trace | 由多个 span 组成的调用链；分布式场景通过 `traceparent` 传播。 |
| OTel | OpenTelemetry | 厂商中立的遥测标准与 SDK；本书通过 OTLP/HTTP 导出到 Jaeger。 |
| OTLP | OpenTelemetry Protocol | 导出遥测数据的协议；HTTP 默认端口 4318，自动追加 `/v1/traces`。 |
| Prometheus | Prometheus | 指标抓取与查询系统；通过 `/metrics` 暴露文本格式指标。 |
| 指标 | Metrics | 计数器（Counter）、直方图（Histogram）、仪表（Gauge）。 |
| 高基数 | High Cardinality | 标签取值过多（如把 UUID 作为 label）导致存储与查询爆炸；应用路由模板做标签。 |
| Grafana | Grafana | 仪表盘可视化，读取 Prometheus 数据源。 |
| Jaeger | Jaeger | 分布式追踪 UI 与后端，本地用 all-in-one 镜像。 |
| `tracing` | tracing | Rust 结构化日志与诊断库；`tracing-subscriber` 负责输出与过滤。 |

## F.6 测试、性能与工程交付

| 中文 | 英文 | 解释 |
|---|---|---|
| 单元测试 | Unit Test | 测试单个函数/模块，放在 `#[cfg(test)] mod tests` 中。 |
| 集成测试 | Integration Test | 从公开 API 入口测试完整流程，位于 `tests/*.rs`；本书通过 `oneshot` 调路由。 |
| 测试隔离 | Test Isolation | 每个测试独立的数据库（`#[sqlx::test]`）与唯一 Redis 键/身份。 |
| 属性测试 | Property-Based Testing | 用 `proptest` 生成随机输入验证不变量（如罚金计算单调、金额不为负）。 |
| 契约测试 | Contract Test | 验证 HTTP 错误信封、OpenAPI 结构等对外约定不漂移。 |
| 基准测试 | Benchmark | 用 `criterion` 量化函数级性能（纳秒~毫秒级统计置信区间）。 |
| 压测 | Load Testing | 用 `oha`/`k6` 对运行中的服务施加并发流量，观察吞吐与延迟分位数（p95/p99）。 |
| 火焰图 | Flame Graph | 采样 CPU 调用栈的可视化，定位热点函数。 |
| nextest | cargo-nextest | 更快的 Rust 测试运行器，支持重试、分片与超时；配置在 `.config/nextest.toml`。 |
| 覆盖率 | Code Coverage | `cargo llvm-cov` 统计行/分支覆盖。 |
| 多阶段构建 | Multi-stage Build | Dockerfile 分阶段：builder 编译、runtime 只拷贝二进制与 CA 证书。 |
| 非 root 用户 | Non-root User | 容器运行用户 uid 10001，降低逃逸影响面。 |
| 就绪/存活探针 | Readiness / Liveness Probe | K8s 探针，分别对应 `/health/ready` 与 `/health/live`。 |
| 只读根文件系统 | readOnlyRootFilesystem | 容器根文件系统只读，可写目录用卷挂载。 |
| 持续集成 | CI (Continuous Integration) | 每次提交自动运行格式、lint、测试、安全审计与镜像构建。 |
| 持续交付 | CD (Continuous Delivery/Deployment) | 自动构建并推送镜像、按版本 tag 发布。 |
| 质量门禁 | Quality Gate | 合并前必须通过的检查集合（fmt/clippy/test/audit/deny）。 |
| 供应链安全 | Supply Chain Security | 锁定依赖、漏洞审计、许可证检查、镜像来源可信。 |
| 模块化单体 | Modular Monolith | 单进程部署但按领域模块化、边界清晰，可逐步拆分服务的架构（第 29 章）。 |
| 服务等级目标 | SLO | 对可用性/延迟/错误率的量化目标，驱动报警与容量规划。 |
| 架构决策记录 | ADR | 记录重要技术决策的背景、选项与后果的短文档（附录模板见第 29 章）。 |
