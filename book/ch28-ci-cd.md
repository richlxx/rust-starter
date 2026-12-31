# 第 28 章 CI/CD：自动化质量门禁与交付流水线

前 27 章我们把 BookHub 从零写成了具备缓存、限流、幂等、文档、可观测性、后台任务、基准测试、安全加固与容器化的生产级服务。但如果没有自动化，每一次合并都要靠人工记得：

- 有没有跑 `cargo fmt`？
- Clippy 有没有新告警？
- 测试在全新环境（空数据库 + 空 Redis）下能不能通过？
- 依赖有没有新披露的漏洞？
- Dockerfile 还能构建吗？版本发布镜像推到哪里？

**CI（Continuous Integration，持续集成）** 把这些检查变成每次提交 / PR 自动执行的「质量门禁」；**CD（Continuous Delivery/Deployment，持续交付/部署）** 把通过检查的制品自动构建成不可变镜像、打上版本标签并交付部署。

本章使用 **GitHub Actions** 搭建 BookHub 的完整 CI 流水线，并提供 `justfile` 让本地命令与 CI 完全一致。核心原则：

> CI 里跑的每一条命令，开发者都应该能在本地用一条短命令复现。

## 本章目标

- 理解 CI/CD 流水线的阶段划分、反馈速度与失败处理
- 编写 GitHub Actions 工作流：格式检查、Clippy、带 PostgreSQL/Redis 服务的全量测试、依赖审计、Docker 构建与 GHCR 发布
- 掌握 GitHub Actions 关键机制：`services` 健康检查、并发取消、权限最小化、依赖缓存、矩阵与条件步骤
- 用 `justfile` 统一本地与 CI 命令（`just ci`）
- 用 Dependabot 自动化依赖更新；了解覆盖率门禁与发布管理
- 建立分支保护规则与团队协作流程
- 识别 CI 常见坑（服务未就绪、缓存失效、密钥泄露、注入风险等）

## 本章对应代码

| 文件 | 说明 |
|---|---|
| `.github/workflows/ci.yml` | 主流水线：`fmt`、`clippy`、`test`（PostgreSQL 17 + Redis 8 services）、`security`（cargo-audit + cargo-deny）、`docker`（构建，`v*` tag 推送 GHCR） |
| `.github/dependabot.yml` | Cargo / GitHub Actions / Docker 依赖每周自动更新 PR |
| `justfile` | 本地任务入口：`just fmt`、`lint`、`test`、`ci`、`bench`、`infra-up`、`stack-up`、`audit` 等 |
| `code/**`（格式化） | 第 28 章提交中包含对整个 workspace 执行的 `cargo fmt --all`，让格式检查从第一天就全绿 |

> 说明：本章在本地验证了 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace --locked` 与 `docker compose config`；GitHub Actions 工作流需要在仓库托管到 GitHub 后由推送/PR 触发运行。

## 28.1 CI 流水线设计

### 28.1.1 阶段划分与反馈速度

```text
提交 / PR
   │
   ├─▶ [1] rustfmt       ~10s    最快失败：格式问题不应浪费后续编译时间
   ├─▶ [2] clippy        ~1-2min 静态检查（workspace + 所有 target，-D warnings）
   ├─▶ [3] test          ~3-5min 全量测试（PostgreSQL 17 + Redis 8 services）
   ├─▶ [4] security      ~1-2min cargo-audit + cargo-deny（可并行）
   └─▶ [5] docker build  ~4-6min 多阶段构建验证；仅主分支/v* tag 推送 GHCR
              │
              ▼
         v* tag（如 v1.0.0）→ 生成带版本号的不可变镜像
```

设计原则：

1. **快速失败优先**：`fmt`、`clippy` 不依赖外部服务且最快，先跑；测试耗时最长，独立 job 并行；
2. **与本地一致**：CI 里的命令与 `justfile` 完全一致，避免「本地过了 CI 挂」；
3. **使用锁文件**：所有 Cargo 命令带 `--locked`，`Cargo.toml` 与 `Cargo.lock` 不一致时立即失败，保证可复现构建；
4. **依赖服务容器化**：测试用的 PostgreSQL / Redis 通过 GitHub Actions `services` 启动，不依赖外部环境；
5. **权限最小化**：默认 `contents: read`，只有 docker 发布 job 额外申请 `packages: write`；
6. **并发取消**：同一 PR 连续推送时取消旧流水线，节省额度、让最新结果先到；
7. **可缓存**：Rust 依赖编译缓存 + Docker 层缓存，把流水线耗时控制在可接受范围。

### 28.1.2 全仓格式化：一次必要的整理

第 28 章之前，各章代码按章节逐步演化，虽然符合 rustfmt 风格但并非每一行都经过 `cargo fmt` 校验（`cargo fmt --all -- --check` 当时提示了 296 处差异）。启用 CI 格式门禁前，本章执行了一次 `cargo fmt --all` 并随本章提交，之后所有提交都必须保持格式检查通过：

```bash
cd code
cargo fmt --all -- --check   # CI 中的检查命令（不修改文件，有差异即失败）
cargo fmt --all              # 本地自动修复
```

Rustfmt 只调整空白与换行，不改变语义；格式统一后，代码评审的 diff 更干净，再也不会出现「格式化改动掩盖业务改动」的噪音。

## 28.2 GitHub Actions 工作流详解

`.github/workflows/ci.yml` 共 5 个 job。下面逐段解释关键设计。

### 28.2.1 触发条件、并发与权限

```yaml
on:
  push:
    branches: [main]
  pull_request:

concurrency:
  group: ${{ github.workflow }}-${{ github.ref }}
  cancel-in-progress: true

permissions:
  contents: read

env:
  CARGO_TERM_COLOR: always
```

- `pull_request` 对所有 PR 触发；`push` 只监听 `main`（避免同一分支 push + PR 重复跑两遍），也涵盖合并后的主分支构建；
- `concurrency` 按工作流 + ref 分组，同一 PR 新提交会取消正在跑的旧流水线（`cancel-in-progress: true`），但对 main 分支的发布构建通常不希望被取消，可进一步用 `github.ref != 'refs/heads/main'` 区分；
- `permissions: contents: read` 是仓库级默认最小权限，避免第三方 Action 默认拿到写权限；需要推送镜像的 job 单独声明；
- `CARGO_TERM_COLOR: always` 让 CI 日志里的 cargo 输出带颜色，便于阅读。

### 28.2.2 `fmt`：格式检查

```yaml
  fmt:
    name: Rustfmt
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: rustfmt
      - name: Check formatting
        working-directory: code
        run: cargo fmt --all -- --check
```

- `rust-toolchain.toml` 指定 `stable` + `rustfmt` + `clippy`；工作流里显式安装组件，确保 runner 环境一致；
- 进入 `code/` 工作目录执行，覆盖 workspace 全部成员（bookhub 与所有 snippets）。

### 28.2.3 `clippy`：静态检查与缓存

```yaml
  clippy:
    name: Clippy
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: clippy
      - uses: Swatinem/rust-cache@v2
        with:
          workspaces: code
      - name: Clippy -D warnings
        working-directory: code
        run: cargo clippy --workspace --all-targets --locked -- -D warnings
```

- `--workspace --all-targets`：检查库、二进制、集成测试、示例与 bench（如果漏掉 `--all-targets`，bench/测试里的告警不会在 CI 暴露）；
- `-D warnings`：任何 Clippy 告警视为失败，防止告警长期堆积；
- `Swatinem/rust-cache@v2`：缓存 Cargo registry、git 索引与 `target/` 编译产物；`workspaces: code` 告诉 Action 在 `code/` 下寻找 `Cargo.lock` 与目标目录（缓存键会包含锁文件哈希，依赖变更自动失效）。

### 28.2.4 `test`：带真实依赖服务的全量测试

```yaml
  test:
    name: Test (PostgreSQL 17 + Redis 8)
    runs-on: ubuntu-latest
    services:
      postgres:
        image: postgres:17-alpine
        env:
          POSTGRES_USER: bookhub
          POSTGRES_PASSWORD: bookhub
          POSTGRES_DB: bookhub
        ports:
          - 5432:5432
        options: >-
          --health-cmd "pg_isready -U bookhub -d bookhub"
          --health-interval 5s
          --health-timeout 3s
          --health-retries 10
      redis:
        image: redis:8-alpine
        ports:
          - 6379:6379
        options: >-
          --health-cmd "redis-cli ping"
          --health-interval 5s
          --health-timeout 3s
          --health-retries 10
    env:
      DATABASE_URL: postgres://bookhub:bookhub@localhost:5432/bookhub
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - uses: Swatinem/rust-cache@v2
        with:
          workspaces: code
      - name: Run workspace tests
        working-directory: code
        run: cargo test --workspace --locked
```

这是整条流水线最核心的 job，承载了第 24 章建立的 87 个测试（20 个单元 + 67 个集成/契约/属性测试）：

- **services**：GitHub Actions 在 job 运行期间启动配套容器，并把 `5432`、`6379` 映射到 runner 的 localhost；容器健康的判断依赖 `options` 里的 `--health-*` 参数，健康检查就绪后 job 才会继续执行步骤——避免第 27 章提过的「数据库还没初始化完应用就连接失败」；
- **`DATABASE_URL`**：`sqlx::test` 与配置默认值都需要它；Redis 使用 `config/default.toml` 中的 `redis://127.0.0.1:6379` 恰好命中 services 端口；
- **`cargo test --workspace --locked`**：覆盖 BookHub 与所有章节 snippets 的测试；需 PostgreSQL/Redis 的测试在 CI 上真实运行（与本地一致，不做 Mock）；
- 如果测试并行占用资源较多，可拆分为多个 job（例如 `test-unit` 与 `test-integration`），或使用第 24 章的 `cargo-nextest`（需要 `taiki-e/install-action` 安装 `cargo-nextest`，并把命令替换为 `cargo nextest run -p bookhub --profile ci`）。

### 28.2.5 `security`：依赖与许可证审计

```yaml
  security:
    name: Dependency Audit (cargo-audit + cargo-deny)
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - uses: taiki-e/install-action@v2
        with:
          tool: cargo-audit,cargo-deny
      - name: cargo audit
        working-directory: code
        run: cargo audit
      - name: cargo deny
        working-directory: code
        run: cargo deny check
```

- `taiki-e/install-action` 从预编译二进制缓存安装 `cargo-audit` 与 `cargo-deny`，比 `cargo install` 从源码编译快得多；
- `cargo audit` 检查 RustSec 漏洞库；
- `cargo deny check` 按第 26 章 `code/deny.toml` 检查漏洞、许可证白名单、多版本与来源限制；
- 首次接入时 `cargo deny` 可能因某个依赖的许可证未列入 `allow` 而失败：属于正常流程，按输出逐项评审（许可证兼容性、是否必需）后更新 `deny.toml`，而不是直接删除检查；
- 供应链安全建议：对核心 Action 固定到 commit SHA（如 `actions/checkout@<sha>`），防止 Action 标签被移动导致投毒；同时用 Dependabot 定期升级 SHA。

### 28.2.6 `docker`：构建验证与版本发布

```yaml
  docker:
    name: Docker Build (push on version tags)
    runs-on: ubuntu-latest
    needs: [fmt, clippy, test]
    permissions:
      contents: read
      packages: write
    steps:
      - uses: actions/checkout@v4
      - uses: docker/setup-buildx-action@v3
      - name: Login to GHCR
        if: startsWith(github.ref, 'refs/tags/v')
        uses: docker/login-action@v3
        with:
          registry: ghcr.io
          username: ${{ github.actor }}
          password: ${{ secrets.GITHUB_TOKEN }}
      - name: Build and optionally push image
        uses: docker/build-push-action@v6
        with:
          context: code
          file: code/Dockerfile
          push: ${{ startsWith(github.ref, 'refs/tags/v') }}
          tags: |
            ghcr.io/${{ github.repository }}/bookhub:${{ github.ref_name }}
            ghcr.io/${{ github.repository }}/bookhub:latest
          cache-from: type=gha
          cache-to: type=gha,mode=max
```

- **`needs`**：等格式、静态检查、测试都通过后才构建镜像，节省 CI 资源；
- **验证构建 vs 发布**：普通 PR/push 只构建镜像（`push: false`）验证 Dockerfile 可用；只有推送 `v*` 标签（如 `v1.0.0`）时才登录 GHCR 并推送，`latest` 也仅随版本标签更新；
- **构建上下文**：`context: code`、`file: code/Dockerfile`，与第 27 章 `docker build -t bookhub:local -f Dockerfile .`（在 `code/` 下）一致；
- **GHCR 权限**：`GITHUB_TOKEN` 配合 job 级 `packages: write` 推送到 `ghcr.io/<owner>/<repo>/bookhub`；
- **缓存**：`type=gha` 把 BuildKit 层缓存存到 GitHub Actions 缓存，后续构建复用依赖编译层；
- 安全提醒：工作流里的 `${{ github.* }}` 表达式不要拼接进 `run:` shell 命令中（会带来命令注入风险）；本工作流只把它们作为 Action 输入参数使用。

### 28.2.7 完整流水线视图

```text
PR opened/updated:
  fmt ── clippy ── test ── security ── docker(build only)
                                        │
main merge:  同上（docker build only）   │
tag v1.0.0:  fmt ── clippy ── test ── security ── docker(build + push GHCR)
```

在 GitHub 仓库的 **Settings → Branches → Branch protection rules** 中把 `fmt`、`clippy`、`test`、`security`、`docker` 设为必需检查（required status checks），并禁止直接 push `main`，即可实现「不绿不合」。

## 28.3 本地与 CI 一致：`justfile`

`just` 是类似 `make` 的命令运行器（无构建系统复杂度、跨平台、默认列出任务），或可理解为更现代的 `Makefile + Taskfile`。项目根目录新增 `justfile`：

```just
set shell := ["bash", "-euo", "pipefail", "-c"]

# 列出可用任务
default:
    @just --list

# 格式化检查（与 CI 一致）
fmt:
    cd code && cargo fmt --all -- --check

# 自动格式化整个工作区
fmt-fix:
    cd code && cargo fmt --all

# Clippy 静态检查（-D warnings）
lint:
    cd code && cargo clippy --workspace --all-targets --locked -- -D warnings

# 运行工作区全部测试（需要本地 PostgreSQL 与 Redis）
test *args:
    cd code && cargo test --workspace --locked {{args}}

# 只运行 BookHub 测试
test-bookhub *args:
    cd code && cargo test -p bookhub --locked {{args}}

# 启动基础依赖（PostgreSQL + Redis）
infra-up:
    cd code/bookhub && docker compose up -d postgres redis

# 启动完整栈（app + 基础设施 + 可观测组件）
stack-up:
    cd code/bookhub && docker compose up -d --build

# 本地等价 CI：格式 + 静态检查 + 全部测试
ci: fmt lint test
```

安装与使用：

```bash
cargo install just --locked     # 或 brew install just

just --list                     # 查看所有任务
just infra-up                   # 启动 PostgreSQL + Redis
just ci                         # 本地跑一遍与 CI 相同的门禁
just test-bookhub --test loans  # 透传参数给 cargo test
just audit                      # cargo audit + cargo deny check
```

任务设计要点：

- **依赖组合**：`ci: fmt lint test` 按顺序执行三个 recipe，与 CI 的 job 顺序对应；
- **参数透传**：`test *args` 允许 `just test -p bookhub --test jobs -- --nocapture` 这样的灵活调用；
- **危险命令隔离**：`down` 只做 `docker compose down`（不带 `-v`），需要清库时手工确认（第 27 章坑）；
- **bench 环境变量**：`bench` 设置 `CRITERION_HOME`，规避第 25 章遇到的 Criterion 调用 `cargo metadata` 卡住问题；
- **`cd code && ...`**：justfile 每条 recipe 默认在项目根执行，显式切换目录避免路径歧义。

对 C++ 团队来说，justfile 可以替代散落的 README 命令、Makefile 或 shell 脚本，且 `just ci` 是最可靠的「提交前自检」入口。

## 28.4 自动化依赖更新与覆盖率

### 28.4.1 Dependabot

`.github/dependabot.yml`：

```yaml
version: 2

updates:
  - package-ecosystem: cargo
    directory: /code
    schedule:
      interval: weekly
    open-pull-requests-limit: 10
    groups:
      rust-dependencies:
        patterns: ["*"]

  - package-ecosystem: github-actions
    directory: /
    schedule:
      interval: weekly

  - package-ecosystem: docker
    directory: /code
    schedule:
      interval: weekly
```

- **Cargo**：每周检查 `code/Cargo.lock` 对应依赖的新版本，创建 PR；`groups` 把相关依赖合并成一个 PR（减少 PR 噪音），也可按 `tokio`/`sqlx` 等分组；每个 PR 会自动跑 CI（fmt/clippy/test/security/docker），全绿后再人工评审合并；
- **GitHub Actions**：更新 `actions/checkout` 等 Action 版本；
- **Docker**：更新 Dockerfile 中 `FROM` 镜像标签（基础镜像安全补丁）；
- 对安全漏洞 PR（RustSec 公告）Dependabot 也会创建，应优先处理。

### 28.4.2 覆盖率门禁（可选）

第 24 章介绍了 `cargo-llvm-cov`。可以把覆盖率作为独立 job（或仅对 `main`/定时任务运行）：

```yaml
  coverage:
    runs-on: ubuntu-latest
    services:
      postgres: { /* 同 test job */ }
      redis: { /* 同 test job */ }
    env:
      DATABASE_URL: postgres://bookhub:bookhub@localhost:5432/bookhub
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: llvm-tools-preview
      - uses: taiki-e/install-action@v2
        with:
          tool: cargo-llvm-cov
      - run: cargo llvm-cov --workspace --lcov --output-path lcov.info
        working-directory: code
      - uses: codecov/codecov-action@v5
        with:
          files: code/lcov.info
```

> 上面 services 为示意，复制 test job 的完整 service 定义即可。覆盖率建议先记录基线、关注 PR 是否显著下降，不要把 100% 作为硬性门禁——第 24 章已经说明覆盖率不等于测试质量。

### 28.4.3 定时任务与夜间流水线

除 PR 触发外，建议增加：

- **每日定时安全扫描**（`on: schedule: - cron: '0 2 * * *'`）：即使没有新提交，也重新跑 `cargo audit` / `cargo deny` 和镜像重建扫描，及时发现新披露的依赖漏洞；
- **夜间全量测试 / 压测**：跑 `--profile ci` 的 nextest 重试测试或更长压测，避免主干只在 PR 时被验证。

## 28.5 发布流程与分支策略

### 28.5.1 版本号与发布步骤

推荐 **语义化版本（SemVer）**：`v1.2.3` 对应 `MAJOR.MINOR.PATCH`。

```bash
# 1. 确保 main 全绿且发布说明已更新
git checkout main && git pull

# 2. 打版本标签（annotated tag 可附带说明）
git tag -a v1.0.0 -m "BookHub 1.0.0"

# 3. 推送标签触发 CI 的 docker job 登录 GHCR 并推送镜像
git push origin v1.0.0
```

发布后：

- GHCR 出现 `bookhub:v1.0.0` 与 `bookhub:latest` 两个不可变镜像；
- K8s / Compose 部署时把镜像标签改为 `v1.0.0`（**不要**在生产使用 `latest`，第 27 章）；
- 发布说明列出新功能、破坏性变更、数据库迁移与配置变更。

### 28.5.2 数据库迁移与代码发布的顺序

结合第 27 章迁移策略：

1. **兼容性前提**：迁移必须是向后兼容的（Expand-Contract），新版本代码能兼容旧表结构与新表结构；
2. **部署顺序**：
   - 先应用数据库迁移（当前 BookHub 是应用启动时自动迁移，多副本下 sqlx advisory lock 串行化；更大规模可拆独立迁移 Job）；
   - 再滚动更新应用实例（`maxUnavailable: 0, maxSurge: 1`，readiness 探针确保新实例就绪）；
3. **回滚**：应用回滚到上一版本镜像标签即可；**不要回滚数据库迁移**（可能丢数据），破坏性清理放到更晚版本。

### 28.5.3 分支保护与协作

建议的 GitHub 仓库设置：

| 设置 | 建议值 | 原因 |
|---|---|---|
| 禁止直接 push `main` | 开启（PR 必须） | 所有改动经过评审与 CI |
| 必需检查 | `fmt`, `clippy`, `test`, `security`, `docker` | 不绿不合 |
| 评审人数 | 至少 1 人 | 代码质量与安全评审 |
| 合并方式 | Squash merge | 保持主分支线性历史，每个 PR 一个提交 |
| 新分支要求 | 合并前更新到最新 main | 避免语义冲突 |
| 环境（production）保护 | 手动审批 + 仅允许 `v*` 标签 | 发布可控 |

PR 模板可包含检查清单（对应第 26 章安全清单与第 24 章测试要求）：

```markdown
## 变更说明

## 检查清单
- [ ] 新增/修改接口已更新 OpenAPI（`tests/openapi.rs` 通过）
- [ ] 涉及数据库变更时新增迁移文件且未修改历史迁移
- [ ] 安全相关：权限校验、输入边界、敏感数据不入日志
- [ ] 本地 `just ci` 通过
```

## 28.6 安全与效率进阶

### 28.6.1 CI 本身的安全

- **最小权限**：默认 `contents: read`，只有需要推送镜像的 job 声明 `packages: write`；`pull_request_target` 等危险触发器不要使用（会向 Fork PR 暴露密钥）；
- **密钥管理**：`GITHUB_TOKEN` 自动注入，无需手写密码；部署环境（SSH/Kubeconfig/云密钥）放在 GitHub **Environment secrets** 并开启人工审批；
- **Action 固定版本甚至 SHA**：第三方 Action 使用 `@v4` 标签方便升级，但高安全要求可固定到 commit SHA 并用 Dependabot 更新；
- **避免表达式注入**：不要把 `github.event.pull_request.title`、分支名等不可信字段直接写进 `run:`；需要时通过 `env:` 传递并引用 `"$VAR"`；
- **`--locked`**：防止 CI 意外升级依赖；依赖变更必须显式提交 `Cargo.lock` 并经过评审；
- **缓存投毒认知**：`Swatinem/rust-cache` 默认不缓存来自 Fork PR 的可信度问题由 GitHub Actions 缓存作用域隔离处理；自建缓存要谨慎。

### 28.6.2 提速策略

| 手段 | 效果 | 说明 |
|---|---|---|
| `Swatinem/rust-cache` | 重复构建从 4~6 分钟降到 1~2 分钟 | 缓存 registry 与 target；锁文件变化自动失效 |
| 并行 job（fmt/clippy/test/security） | 总时长约等于最慢 job | 独立 runner 并行 |
| `docker/build-push-action` + `type=gha` 缓存 | 镜像构建复用层 | 多阶段构建的依赖层缓存 |
| 取消旧流水线 `concurrency` | 节省额度 | 新推送立即取消旧运行 |
| 拆分测试 / nextest | 测试耗时下降 | 多个 runner 分片（`--shard`），或 nextest 进程隔离并行 |
| 仅必要时构建 Docker | PR 阶段可选跳过发布 | 条件 `if` 或路径过滤（`paths-ignore: ['book/**']`） |

### 28.6.3 本地复现 CI 失败

```bash
# 格式失败
cd code && cargo fmt --all -- --check
cargo fmt --all

# clippy 失败
cargo clippy --workspace --all-targets --locked -- -D warnings

# 测试失败（确认本地依赖服务已启动）
just infra-up
DATABASE_URL=postgres://bookhub:bookhub@localhost:5432/bookhub \
  cargo test --workspace --locked

# 依赖审计失败
just audit

# Docker 构建失败（注意构建上下文必须是 code/）
cd code && docker build -t bookhub:local -f Dockerfile .
```

或者直接 `just ci` 一次跑完格式化 + clippy + 全量测试。

## C++ 开发者对照

| 主题 | C++ 常见做法 | Rust / BookHub 做法 |
|---|---|---|
| CI 平台 | Jenkins / GitLab CI / Buildkite + 自建脚本 | GitHub Actions YAML，托管 runner + services 容器 |
| 格式检查 | clang-format + 脚本 | `cargo fmt --all -- --check`（rustfmt 内置） |
| 静态分析 | clang-tidy / cppcheck / PVS-Studio | `cargo clippy --workspace --all-targets -- -D warnings` |
| 构建缓存 | ccache / sccache / Bazel 远程缓存 | `Swatinem/rust-cache` + Cargo 增量编译；Docker BuildKit gha 缓存 |
| 测试服务依赖 | Docker Compose 拉数据库 + 等待脚本 | GitHub Actions `services` + `--health-cmd` 健康检查 |
| 依赖审计 | Conan audit / Snyk / OWASP Dependency-Check | `cargo audit` + `cargo deny`（RustSec 公告 + 许可证 + 来源） |
| 自动更新 | Dependabot / Renovate | 同样使用 Dependabot，支持 cargo/actions/docker 生态 |
| 本地任务入口 | Makefile / CMake preset / shell 脚本 | `justfile`（`just ci` / `just test-bookhub`） |
| 发布制品 | 编译产物 tar 包 / 容器镜像推私有 registry | 多阶段 Docker 镜像推 GHCR，按 SemVer tag 触发 |
| 流水线定义安全 | Jenkins 凭据 + Groovy 脚本注入风险 | 最小权限 `permissions`、表达式不拼 shell、Environment secrets |

心智转换：CI 不是额外负担，而是把第 24~27 章的纪律（测试、静态检查、依赖审计、容器构建）变成每次提交的自动反馈。Rust 工具链高度统一（rustfmt/clippy/cargo test/cargo deny 都是标准工具），搭建 CI 比拼装 C++ 工具链简单得多；难点主要在服务依赖（PostgreSQL/Redis）与构建耗时优化。

## 常见坑

1. **services 健康检查没配或配错**：只写 `ports` 不写 `options: --health-cmd ...`，job 可能在 PostgreSQL 尚未接受连接时就开始跑测试，产生随机失败；使用官方健康命令并设置合理重试次数。
2. **忘记设置 `DATABASE_URL`**：`sqlx::test` 需要它；本地 `.env` 不会被 CI 读取（也没提交），必须在 workflow `env` 中显式提供。
3. **CI 没有 Redis**：很多测试（限流、幂等、缓存、认证刷新令牌）依赖 Redis 6379；只起 PostgreSQL 会大面积失败。
4. **本地格式化过不了 CI**：合并前没跑 `cargo fmt`；用 `just fmt-fix` 后 `just ci` 自检，分支保护强制必需检查。
5. **Clippy 漏掉测试 / bench 目标**：只跑 `cargo clippy` 默认不检查 `--all-targets`，测试或 bench 中的告警会漏过；CI 统一 `--all-targets --workspace -- -D warnings`。
6. **`--locked` 失败**：修改 `Cargo.toml` 后没有在本地重新解析依赖生成 `Cargo.lock` 并提交；CI 使用 `--locked` 会直接失败，这是期望行为，提示你提交锁文件。
7. **缓存路径写错**：workspace 在 `code/` 下，`Swatinem/rust-cache` 需 `workspaces: code`，否则缓存不命中或找不到锁文件。
8. **`cargo deny` 首次运行因许可证白名单失败**：属于正常审计流程；评审每个许可证后更新 `code/deny.toml`，不要直接删除安全 job。
9. **在 `run:` 中直接插入 GitHub 事件字段**：例如 `run: echo "${{ github.event.pull_request.title }}"` 可能被恶意 PR 标题注入命令；使用环境变量传值并始终双引号引用。
10. **给所有 job 开放 `write` 权限**：默认权限过大，一旦第三方 Action 被投毒可修改仓库；全局 `contents: read`，按 job 精细授权。
11. **Fork PR 拿不到 Secrets**：`GITHUB_TOKEN` 只读、仓库 secrets 不注入 Fork PR；发布推送步骤应只在 tag / 主分支内部触发（本工作流已用 `startsWith(github.ref, 'refs/tags/v')` 限制）。
12. **Docker 构建上下文错误**：BookHub 是 workspace 成员，在 `code/` 外执行 `docker build .` 会缺少根 `Cargo.toml`/`Cargo.lock`；CI 中 `context: code`、`file: code/Dockerfile`。
13. **镜像每次发布都用 `latest`**：生产无法追溯版本、回滚困难；版本号 tag + 不可变 digest。
14. **流水线太慢导致团队绕过 CI**：`cargo build --release` + 全量 Docker 构建每次都跑且没有缓存；利用 rust-cache、BuildKit gha 缓存、按 job 并行与 concurrency 取消旧运行；必要时把 Docker 构建改为仅 main/tag 运行。
15. **把 CI 当唯一验证环境**：有些问题（弱网、并发量、数据规模）CI 测不出来，需要结合第 25 章压测、预发环境演练与第 26 章安全扫描；CI 是最低门槛而非全部。
16. **定时安全扫描缺失**：漏洞公告每天都有，没有新提交不代表依赖安全；配置 `schedule` 夜间跑 `cargo audit` 与镜像重建扫描。

## 小结与练习

本章为 BookHub 建立了从代码提交到镜像发布的自动化交付流水线：

- **GitHub Actions** `.github/workflows/ci.yml`：
  - `fmt`：`cargo fmt --all -- --check`（全仓已完成一次 rustfmt 统一）
  - `clippy`：`--workspace --all-targets --locked -- -D warnings` + rust-cache
  - `test`：`cargo test --workspace --locked`，通过 services 启动真实 PostgreSQL 17 + Redis 8 并配置健康检查与 `DATABASE_URL`
  - `security`：`cargo audit` + `cargo deny check`（第 26 章 `deny.toml`）
  - `docker`：基于 `code/` 上下文构建第 27 章 Dockerfile，`v*` 标签时登录 GHCR 推送镜像，使用 gha 构建缓存
- **Dependabot**：每周更新 Cargo、GitHub Actions 与 Docker 基础镜像，Cargo 依赖分组减少 PR 噪音
- **justfile**：本地与 CI 一致的 `just fmt` / `lint` / `test` / `ci` / `bench` / `infra-up` / `stack-up` / `audit`
- **发布与协作**：SemVer 标签触发发布、迁移与滚动更新顺序、分支保护必需检查与 PR 检查清单
- **安全与效率**：最小权限、表达式注入防护、缓存与并行提速、覆盖率可选 job、本地复现方法

练习：

1. 在 `ci.yml` 中新增 `coverage` job（使用第 28.4 节的 `cargo-llvm-cov` 与 test job 相同的 services），上传 lcov 到 Codecov 或作为 artifact；再为 `main` 添加夜间 `schedule` 运行全量安全扫描。
2. 用 `cargo-nextest` 替换 test job 中的 `cargo test`：通过 `taiki-e/install-action` 安装，运行 `cargo nextest run --workspace --profile ci`，并对比两种方式耗时与输出。
3. 为工作流添加路径过滤：文档 `book/**` 变更时跳过 Docker 构建但仍跑文档检查（或新增 markdown lint），并解释为什么 `fmt`/`clippy` 不能用 `paths` 忽略 Rust 代码之外的变更时误跳过。
4. 在 `justfile` 中新增 `coverage`、`nextest`、`docker-build` 任务，并实现 `just release v1.0.0` 自动创建 annotated tag 并提示推送命令（注意不要在 recipe 中自动 `git push`）。
5. 模拟一次供应链风险评审：把 `ci.yml` 中第三方 Action 固定到 commit SHA（可通过 `gh api repos/<owner>/<repo>/commits/<tag>` 获取），并说明 Dependabot 如何更新这些 SHA。
6. 设计一套预发/生产部署流水线（文字方案即可）：镜像构建 → 部署测试环境自动冒烟 → 人工审批 → 生产滚动更新（迁移 Job 先行）→ 健康检查与自动回滚条件。

下一章是全书收尾：**架构演进与总结**——回顾 BookHub 的演进路线，讨论微服务拆分、模块化单体、事件驱动、读写分离与缓存一致性、可观测性治理，以及从本书出发继续深入 Rust 后端的学习路线。
