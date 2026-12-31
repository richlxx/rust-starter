# Rust 后端开发实战：Axum 从入门到生产

以图书借阅系统 **BookHub** 为主线，面向有其他语言（C++/Go/Java 等）编程经验、零 Rust 基础读者的 Rust 后端开发图书。

## 仓库结构

```text
rust-starter/
├── book/                      # 书稿（Markdown，mdBook 兼容）
│   ├── SUMMARY.md
│   ├── preface.md
│   └── ch01-*.md …            # 各章正文
└── code/                      # Cargo workspace
    ├── Cargo.toml
    ├── snippets/              # 随书小示例（ch01 ~ ch10）
    └── bookhub/               # 主线项目 BookHub（第 8 章起）
```

## 阅读进度

| 部分 | 章节 | 主题 | 状态 |
|---|---|---|---|
| 一 | ch01 ~ ch06 | Rust 语言基础（面向有经验程序员） | ✅ 已完成 |
| 二 | ch07 ~ ch10 | 走进 Axum：服务、路由、提取器、异步、中间件 | ✅ 已完成 |
| 三 | ch11 ~ ch17 | 工程奠基与核心业务 | ✅ 已完成 |
| 四 | ch18 ~ ch23 | 生产级能力 | ✅ 已完成 |
| 五 | ch24 ~ ch26 | 质量、性能与安全 | ✅ 已完成 |
| 六 | ch27 ~ ch29 | 交付、运维与架构演进 | ✅ 已完成 |
| 附录 | A ~ H | 环境 / 依赖 / 数据库 / API / FAQ / 术语 / 语言对照 / ORM 选型 | ✅ 已完成 |

## 章节与 Git tag 对照

每章一个提交与 tag，`git diff ch10..ch11` 即该章源码改动。

| Tag | 章节 | 代码 |
|---|---|---|
| `ch01` | 第 1 章 导读、环境与 Cargo | `code/snippets/ch01-hello` |
| `ch02` | 第 2 章 类型、变量与所有权 | `code/snippets/ch02-ownership` |
| `ch03` | 第 3 章 借用、生命周期与智能指针 | `code/snippets/ch03-borrow` |
| `ch04` | 第 4 章 结构体、枚举、模式匹配与 Trait | `code/snippets/ch04-types` |
| `ch05` | 第 5 章 泛型、闭包、迭代器与错误处理 | `code/snippets/ch05-generics` |
| `ch06` | 第 6 章 模块、并发与异步入门 | `code/snippets/ch06-concurrency` |
| `ch07` | 第 7 章 第一个 Axum 服务 | `code/snippets/ch07-hello` |
| `ch08` | 第 8 章 路由、提取器与响应 | `code/snippets/ch08-extractors`、`code/bookhub`（骨架） |
| `ch09` | 第 9 章 异步 Rust 与 Tokio 实战 | `code/snippets/ch09-async`、bookhub 优雅关闭 |
| `ch10` | 第 10 章 Tower 与中间件 | `code/snippets/ch10-layers`、bookhub 中间件栈 |
| `ch11` | 第 11 章 配置、日志与项目架构 | bookhub `config`/`error`/`telemetry`/`state` |
| `ch12` | 第 12 章 SQLx 与数据库基础 | bookhub `db` 模块、迁移、`/health/ready` |
| `ch13` | 第 13 章 用户模块：注册、登录与密码安全 | bookhub `modules/users` |
| `ch14` | 第 14 章 JWT 认证与 Refresh Token | bookhub `auth`、`cache`、`/users/me` |
| `ch15` | 第 15 章 图书与目录管理 | bookhub `modules/authors`、`categories`、`books`、`pagination` |
| `ch16` | 第 16 章 借阅核心：事务与并发控制 | bookhub `modules/copies`、`loans`、迁移 `0002` |
| `ch17` | 第 17 章 评论、评分与预约排队 | bookhub `modules/reviews`、`reservations`、借阅联动 |
| `ch18` | 第 18 章 Redis 缓存实战：详情、热榜与三大经典问题 | bookhub `cache`、图书详情/热榜缓存、写路径失效 |
| `ch19` | 第 19 章 中间件实战：Redis 限流与操作审计 | bookhub `rate_limit`、`modules/audit`、路由分组装配 |
| `ch20` | 第 20 章 API 工程化：约定、错误码与幂等键 | bookhub `idempotency` 中间件、`tests/idempotency.rs` |
| `ch21` | 第 21 章 OpenAPI 文档与 Swagger UI | bookhub `openapi.rs`、`ToSchema`/`IntoParams`/`#[utoipa::path]`、`/swagger-ui` |
| `ch22` | 第 22 章 可观测性：结构化日志、指标与链路追踪 | bookhub `telemetry.rs`、`metrics.rs`、OTLP→Jaeger、Prometheus/Grafana/Jaeger compose |
| `ch23` | 第 23 章 后台任务与定时作业 | bookhub `jobs/`、`modules/stats`、`/admin/stats/overview`、咨询锁调度 |
| `ch24` | 第 24 章 质量保障：测试策略与工程实践 | bookhub `tests/property.rs`、`tests/errors.rs`、`compute_fine` 修复、nextest 配置 |
| `ch25` | 第 25 章 性能优化：基准、SQL 与压测 | bookhub `benches/hot_paths.rs`、迁移 `0003` 索引、release profile |
| `ch26` | 第 26 章 安全加固：OWASP API Security 实战 | bookhub `security.rs`、CORS 白名单、登录计时均衡、`deny.toml`、`tests/security.rs` |
| `ch27` | 第 27 章 容器化与部署 | `code/Dockerfile`、`prod.toml`、完整 Compose、`deploy/k8s/*` |
| `ch28` | 第 28 章 CI/CD：自动化质量门禁与交付流水线 | `.github/workflows/ci.yml`、Dependabot、`justfile`、全仓 rustfmt |
| `ch29` | 第 29 章 架构演进与总结 + 附录 A–G | 书稿收尾：模块化单体与演进路线、环境/依赖/数据库/API/FAQ/术语/语言对照 |
| `docs` | 附录 H SQLx 与 ORM 选型对比 | 对比 SQLx、SeaORM、Diesel，并给出 BookHub 保持 SQLx 的理由与渐进迁移路径 |

全部 29 章与附录 A–H 已完成；`ch29` tag 包含第 29 章正文与附录 A–G，附录 H 在后续提交中补充。

## 如何运行

环境要求：Rust stable 1.101（`rust-toolchain.toml` 已声明；workspace MSRV 为 1.88）。

```bash
cd code

# 运行全部测试（单元 + 集成 + 文档测试）
cargo test --workspace

# 运行静态检查
cargo clippy --workspace --all-targets -- -D warnings

# 运行示例
cargo run -p ch01-hello -- Rust
cargo run -p ch02-ownership
```

第 12 章起需要 PostgreSQL（后续章节还需要 Redis）：

```bash
cd code/bookhub
docker compose up -d postgres redis
cp .env.example .env          # 本地变量模板（DATABASE_URL 等）

# 在 code/bookhub 目录启动（配置按当前工作目录查找），启动时自动执行迁移
cargo run -p bookhub

# 测试：sqlx::test 需要显式导出 DATABASE_URL（Redis 需可用）
DATABASE_URL=postgres://bookhub:bookhub@localhost:5432/bookhub cargo test -p bookhub
```

## 本地构建书稿（可选）

```bash
cargo install mdbook
mdbook serve book
```
