# 附录 A 环境搭建与工具链

本附录汇总阅读与运行本书代码所需的环境、版本、工具安装与常见问题。

## A.1 版本要求

| 组件 | 版本 | 说明 |
|---|---|---|
| Rust | stable 1.101.0（验证版本） | `rust-toolchain.toml` 使用 `stable` 通道；workspace MSRV 为 **1.88**（utoipa 6 要求） |
| Cargo | 随 Rust 安装 | workspace 与 `Cargo.lock` 管理依赖 |
| Docker | 24+ 与 Docker Compose v2 | 运行 PostgreSQL / Redis / 可观测组件 / 镜像构建 |
| PostgreSQL | 17（`postgres:17-alpine`） | 第 12 章起需要 |
| Redis | 8（`redis:8-alpine`） | 第 14 章起需要 |
| 浏览器 | 现代浏览器 | 访问 Swagger UI / Jaeger / Grafana |

## A.2 安装 Rust

Linux / macOS：

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

rustup show
rustc --version      # 应为 1.88 或更新的 stable（本书验证版本 1.101.0）
cargo --version
rustup component add rustfmt clippy llvm-tools-preview
```

Windows：

- 安装 [rustup-init.exe](https://rustup.rs/)；
- 推荐使用 WSL2（Ubuntu）开发，命令与 Linux 一致；
- 若原生运行，需要 Visual Studio C++ Build Tools（链接器），部分脚本命令（如 `just`、shell 重定向）需在 Git Bash/PowerShell 中调整。

国内网络可配置镜像（crates.io sparse 镜像、rustup 镜像），或设置代理；CI 环境通常无需额外配置。

## A.3 获取代码与首次运行

```bash
git clone <repo-url> rust-starter
cd rust-starter

# 1. 运行不依赖外部服务的章节示例（ch01 ~ ch10）
cd code
cargo test --workspace --exclude bookhub
cargo run -p ch01-hello -- Rust

# 2. 启动 BookHub 所需基础设施
cd bookhub
docker compose up -d postgres redis

# 3. 配置环境变量
cp .env.example .env
# 确认 .env 中 DATABASE_URL=postgres://bookhub:bookhub@localhost:5432/bookhub

# 4. 启动 BookHub（自动执行迁移；必须在 code/bookhub 目录下启动，配置文件按当前目录查找）
cd code/bookhub
cargo run -p bookhub
# 访问 http://127.0.0.1:3000/health/live

# 5. 运行 BookHub 测试（sqlx::test 需要显式提供 DATABASE_URL）
DATABASE_URL=postgres://bookhub:bookhub@localhost:5432/bookhub \
  cargo test -p bookhub
```

> 注意：`config/default.toml` 与 `config/<env>.toml` 是相对**当前工作目录**查找的。在 `code/bookhub` 目录下运行 `cargo run -p bookhub`（Cargo 会自动向上找到 workspace），或设置 `BOOKHUB_CONFIG_DIR` 指向 `code/bookhub/config`。仓库根 `just run` 已切到该目录。`.env` 中的 `DATABASE_URL` 只对加载了 `dotenvy` 的进程生效，运行 `sqlx::test` 时建议像上面一样在命令行显式带上。

## A.4 Docker Compose 服务一览

在 `code/bookhub/` 下：

```bash
# 只启动基础依赖（开发最常用，快）
docker compose up -d postgres redis

# 启动完整栈（含应用与观测组件，需要先构建镜像）
docker compose up -d --build

# 查看状态 / 日志
docker compose ps
docker compose logs -f app

# 停止（保留卷）；彻底清理数据（慎用，会丢数据库与上传文件）
docker compose down
docker compose down -v
```

| 服务 | 端口 | 用途 |
|---|---|---|
| `app` | 3000 | BookHub（完整栈时） |
| `postgres` | 5432 | 业务数据库 |
| `redis` | 6379 | 缓存 / 限流 / 幂等 / 刷新令牌 |
| `jaeger` | 16686（UI）、4318（OTLP/HTTP） | 链路追踪 |
| `prometheus` | 9090 | 指标抓取与查询 |
| `grafana` | 3001 | 仪表盘（admin / admin，本地） |

如果端口被占用，可修改 `docker-compose.yml` 的宿主机端口映射，并同步修改本地配置（`BOOKHUB__DATABASE__URL` / `BOOKHUB__REDIS__URL` 或 `config/dev.toml`）。

## A.5 常用开发工具（可选）

```bash
# 任务入口
cargo install just --locked

# 更快的测试运行器（第 24 章）
cargo install cargo-nextest --locked

# 覆盖率（第 24 章）
cargo install cargo-llvm-cov --locked

# 依赖安全审计（第 26 章）
cargo install cargo-audit --locked
cargo install cargo-deny --locked

# 基准报告已内置 criterion；压测工具（第 25 章）
cargo install oha --locked
# k6 见 https://k6.io/docs/get-started/installation/

# 火焰图（第 25 章，需系统安装 perf）
cargo install flamegraph --locked
```

## A.6 IDE 与编辑器

- **VS Code**：安装 `rust-analyzer`、`CodeLLDB`（调试）、`Even Better TOML`（编辑配置）、`Docker`、`YAML`；
- **RustRover / IntelliJ**：内置 Rust 支持；
- **Neovim / Vim**：`rustaceanvim` / `rust.vim` + `rust-analyzer`；
- 推荐开启保存时 `rustfmt`，并在提交前运行 `just ci`。

`rust-analyzer` 首次索引整个 workspace（含依赖与宏展开）会占用较多内存，属正常现象；可在 `rust-analyzer` 设置中启用 `check.command = clippy` 直接在编辑器看到 Clippy 告警。

## A.7 本地服务检查与排障

```bash
# 检查 PostgreSQL 容器健康与连接
docker compose ps postgres
docker exec -it bookhub-postgres-1 psql -U bookhub -d bookhub -c "SELECT version();"

# 检查 Redis
docker exec -it bookhub-redis-1 redis-cli ping
docker exec -it bookhub-redis-1 redis-cli INFO keyspace

# 查看数据库迁移记录
docker exec -it bookhub-postgres-1 psql -U bookhub -d bookhub \
  -c "SELECT version, description, success FROM _sqlx_migrations ORDER BY version;"

# 重置开发数据库（会清空数据，慎用）
cd code/bookhub && docker compose down -v postgres && docker compose up -d postgres
```

常见问题：

| 现象 | 原因与解决 |
|---|---|
| `加载配置失败：configuration file "config/default.toml" not found` | 工作目录不对：`cd code/bookhub` 再启动 |
| `connection refused` 连 PostgreSQL/Redis | 容器未启动或未健康：`docker compose up -d postgres redis`，`docker compose ps` 确认 healthy |
| `sqlx::test` 报 DATABASE_URL 相关错误 | 测试命令前加 `DATABASE_URL=postgres://bookhub:bookhub@localhost:5432/bookhub` |
| 端口 5432/6379/3000 被占用 | 本机已有 PostgreSQL/Redis 或其他服务；停止冲突进程或改 Compose 宿主机端口映射并同步配置 |
| `error: package ... requires rustc 1.88` | 升级 Rust：`rustup update stable` |
| 测试偶发失败（限流/时间） | 检查是否有残留 Redis 窗口键、系统时间；重新运行并参考第 24 章隔离手法 |
| Criterion 卡住 | 设置 `CARGO_TARGET_DIR` 或 `CRITERION_HOME`（第 25 章坑） |
| 容器构建失败/网络慢 | 首次需拉取基础镜像与 crates；配置国内镜像或代理，或先在本地 `cargo build --release` 验证 |

## A.8 离线/受限网络提示

- 所有依赖已在 `Cargo.lock` 锁定，一次 `cargo fetch` 后离线可用（构建缓存完整时 `--offline`）；
- Docker 基础镜像（postgres/redis/prometheus/grafana/jaeger/rust/debian）提前 `docker pull` 可避免演示时等待；
- `cargo-audit` 需要访问 RustSec 公告库（或使用本地镜像）；CI 中需要网络。
