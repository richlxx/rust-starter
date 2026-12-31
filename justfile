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

# 使用 nextest 运行 BookHub 测试
nextest:
    cd code && cargo nextest run -p bookhub

# 启动 BookHub 开发服务（需先 infra-up）
run:
    cd code/bookhub && cargo run -p bookhub

# 运行 Criterion 微基准（设置 CRITERION_HOME 避免 cargo metadata 目录锁问题）
bench:
    CRITERION_HOME="$PWD/code/target/criterion" cargo bench --manifest-path code/Cargo.toml -p bookhub --bench hot_paths

# 启动基础依赖（PostgreSQL + Redis）
infra-up:
    cd code/bookhub && docker compose up -d postgres redis

# 启动完整栈（app + 基础设施 + 可观测组件）
stack-up:
    cd code/bookhub && docker compose up -d --build

# 停止所有容器（保留数据卷）
down:
    cd code/bookhub && docker compose down

# 依赖安全审计
audit:
    cd code && cargo audit && cargo deny check

# 本地等价 CI：格式 + 静态检查 + 全部测试
ci: fmt lint test
