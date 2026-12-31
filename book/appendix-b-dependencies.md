# 附录 B 依赖清单

所有依赖统一在 `code/Cargo.toml` 的 `[workspace.dependencies]` 声明版本与特性，各 crate（`bookhub` 与 `snippets/*`）通过 `.workspace = true` 引用，保证全仓库版本一致。完整精确版本以 `code/Cargo.lock` 为准。

## B.1 运行时依赖（BookHub）

| Crate | 版本（验证时） | 启用特性 | 用途与章节 |
|---|---|---|---|
| `axum` | 0.8.9 | `multipart` | Web 框架：路由、提取器、响应、中间件（ch07 起） |
| `tokio` | 1.55.1 | `rt-multi-thread`, `macros`, `sync`, `time`, `net`, `signal` | 异步运行时（ch06、ch09） |
| `tokio-util` | 0.7.20 | `rt` | `CancellationToken` 后台任务优雅停机（ch23） |
| `tower` | 0.5.x | `util`（dev） | `ServiceExt::oneshot` 测试（ch24） |
| `tower-http` | 0.7.1 | `cors`, `trace`, `compression-gzip`, `timeout`, `request-id`, `fs` | CORS、TraceLayer、压缩、超时、请求 ID、静态文件（ch10、ch22、ch26） |
| `serde` | 1.x | `derive` | 请求/响应序列化（ch04 起） |
| `serde_json` | 1.x | — | JSON 解析、审计详情、幂等快照、OTel 测试 |
| `sqlx` | 0.9.1 | `runtime-tokio`, `tls-rustls`, `postgres`, `macros`, `migrate`, `uuid`, `chrono`, `json` | PostgreSQL 连接池、查询、事务、迁移（ch12 起） |
| `uuid` | 1.26.1 | `v7`, `serde` | UUID v7 主键、请求 ID、trace 兜底 ID（ch12 起） |
| `chrono` | 0.4.46 | `serde` | 时间类型、逾期/预约/统计日期计算（ch16 起） |
| `redis` | 1.8.6 | `tokio-comp`, `connection-manager` | 缓存、刷新令牌、限流 Lua、幂等、预约队列辅助（ch14、ch18~ch20） |
| `argon2` | 0.6.0 | 默认 | 密码哈希与校验（ch13） |
| `jsonwebtoken` | 12.0.0 | `rust_crypto` | JWT 访问令牌签发/校验（ch14） |
| `validator` | 0.21.0 | `derive` | 请求 DTO 字段校验（ch11、ch13 起） |
| `thiserror` | 2.x | — | `AppError` 领域错误定义（ch05、ch11） |
| `anyhow` | 1.x | — | 内部错误链包装（不直接暴露给客户端） |
| `config` | 0.15.25 | 默认 | `default.toml` / `<env>.toml` / `BOOKHUB__` 环境变量加载（ch11） |
| `dotenvy` | 0.15.x | — | 加载 `.env`（ch11） |
| `tracing` | 0.1.x | — | 结构化日志与 span（ch11、ch22） |
| `tracing-subscriber` | 0.3.24 | `env-filter`, `json`, `registry` | 订阅者组合：Pretty/JSON、EnvFilter、OTel Layer（ch11、ch22） |
| `tracing-opentelemetry` | 0.34.0 | 默认关闭（仅 trace） | 将 tracing span 桥接为 OpenTelemetry span（ch22） |
| `opentelemetry` | 0.33.1 | `trace` | OTel API：Context、SpanContext、TraceId（ch22） |
| `opentelemetry_sdk` | 0.33.1 | `trace` | Provider、批量处理器、Resource（ch22） |
| `opentelemetry-otlp` | 0.33.1 | `trace`, `http-proto`, `reqwest-blocking-client` | OTLP/HTTP 导出 span 到 Jaeger（ch22） |
| `prometheus` | 0.14.0 | 默认 | 指标注册表、Counter/Histogram、文本编码（ch22） |
| `utoipa` | 6.0.0 | `chrono`, `uuid` | OpenAPI 3.1 注解、Schema、Params 派生（ch21） |
| `utoipa-swagger-ui` | 10.0.2 | `axum`, `vendored` | 内嵌 Swagger UI 静态资源（ch21） |

> `opentelemetry-otlp` 选择 `reqwest-blocking-client` 是为了匹配默认线程式 `BatchSpanProcessor`；若改用异步客户端需启用对应的异步批处理器特性（见第 22 章）。

## B.2 开发与测试依赖

| Crate | 版本 | 作用 |
|---|---|---|
| `tower` | 0.5（`util`） | 集成测试 `ServiceExt::oneshot` |
| `proptest` | 1.12.0 | 属性测试（ch24） |
| `criterion` | 0.8.2 | 微基准（ch25，`[[bench]] harness = false`） |

## B.3 关键工具与外部服务

| 组件 | 版本/镜像 | 说明 |
|---|---|---|
| PostgreSQL | `postgres:17-alpine` | 业务数据库；`sqlx::test` 需要用户有建库权限（Compose 中 `bookhub` 为 superuser） |
| Redis | `redis:8-alpine` | 缓存、限流、幂等、刷新令牌 |
| Jaeger | `jaegertracing/all-in-one:1.62.0` | 本地链路追踪（OTLP/HTTP 4318） |
| Prometheus | `prom/prometheus:v3.1.0` | 指标抓取与 PromQL |
| Grafana | `grafana/grafana:11.4.0` | 仪表盘 |
| Rust 基础镜像 | `rust:1-slim-bookworm` | 多阶段构建 builder（生产建议固定具体版本/digest） |
| 运行镜像 | `debian:bookworm-slim` | 多阶段构建 runtime |

## B.4 MSRV 与升级策略

- **MSRV**：workspace `rust-version = "1.88"`。第 21 章引入 utoipa 6 时需要 Rust 1.88；同时借助 1.88 稳定化的 `let ... && ...` let-chains 简化了多处嵌套 `if let`；
- **锁定**：应用项目提交 `Cargo.lock`；CI 使用 `--locked`；升级依赖通过 Dependabot / 手动 `cargo update -p <crate>` 并跑全量测试；
- **特性最小化**：第三方依赖关闭不必要默认特性（如 sqlx 关闭默认特性按需启用、OpenTelemetry 只开 trace），减少编译时间与攻击面；
- **重复依赖检查**：`cargo tree -d` 查看同一 crate 的多版本（传递依赖导致的多版本常见，cargo-deny `multiple-versions = "warn"` 监控）；
- **安全审计**：`cargo audit`（漏洞公告）+ `cargo deny check`（`code/deny.toml` 白名单许可证、禁止未知来源）；
- **许可证**：除 `code/deny.toml` 列出的常见宽松许可证外，新增依赖需人工评审。

## B.5 Workspace 成员

```text
code/
├── Cargo.toml / Cargo.lock
├── bookhub/                 # 主线项目（ch08 骨架，ch11 起完整）
└── snippets/
    ├── ch01-hello           # 第一个程序、Cargo、命令行参数
    ├── ch02-ownership       # 所有权、借用、移动语义
    ├── ch03-borrow          # 生命周期、智能指针
    ├── ch04-types           # 结构体、枚举、模式匹配、Trait
    ├── ch05-generics        # 泛型、闭包、迭代器、错误处理
    ├── ch06-concurrency     # 模块、线程、通道、async 入门
    ├── ch07-hello           # 第一个 Axum 服务
    ├── ch08-extractors      # 路由、提取器、响应
    ├── ch09-async           # Tokio 实战
    └── ch10-layers          # Tower 与中间件
```

各示例 crate 的 README/源码注释说明对应章节核心概念；`cargo test --workspace` 会同时验证示例与 BookHub。
