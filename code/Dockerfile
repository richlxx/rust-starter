# syntax=docker/dockerfile:1.7
# 多阶段构建：builder 编译 release 二进制，runtime 仅保留运行所需文件，非 root 用户运行。
# 构建上下文为 code/（workspace 根目录）：
#   docker build -t bookhub:local -f Dockerfile .
# 生产环境建议把基础镜像固定到具体 digest，并定期重建修复基础镜像漏洞。

FROM rust:1-slim-bookworm AS builder

WORKDIR /src

# 先复制整个 workspace（Cargo.toml 中声明了 snippets 与 bookhub 成员）；
# 如追求更快的增量缓存，可改用 cargo-chef 拆分依赖层。
COPY . .

RUN cargo build --locked --release -p bookhub

FROM debian:bookworm-slim AS runtime

# curl 用于容器健康检查；ca-certificates 供未来 HTTPS 出站使用
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home-dir /app --shell /usr/sbin/nologin bookhub \
    && mkdir -p /app/uploads \
    && chown -R bookhub:bookhub /app

WORKDIR /app

COPY --from=builder /src/target/release/bookhub /usr/local/bin/bookhub
COPY --from=builder /src/bookhub/config ./config

USER bookhub

ENV BOOKHUB_ENV=prod \
    RUST_LOG=bookhub=info,tower_http=info \
    LOG_FORMAT=json

EXPOSE 3000

HEALTHCHECK --interval=15s --timeout=3s --start-period=20s --retries=3 \
    CMD curl -fsS http://127.0.0.1:3000/health/live || exit 1

ENTRYPOINT ["bookhub"]
