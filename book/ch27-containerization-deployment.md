# 第 27 章 容器化与部署

到目前为止，我们一直用 `cargo run` 在本机运行 BookHub，并用 Docker Compose 启动 PostgreSQL 与 Redis。开发环境这样很方便，但交付给测试、预发和生产环境时，需要一套**可重复、可审计、与机器环境解耦**的部署方式：

- 同一个镜像在开发、CI、生产运行，消除「我机器上是好的」；
- 镜像最小化、非 root 运行、不含密钥与构建工具，减小攻击面；
- 应用与数据库、缓存、监控组件一套编排，一条命令拉起完整环境；
- 数据库迁移、健康探针、优雅停机、滚动升级有明确策略；
- 知道如何把这个 Compose 组合映射到 Kubernetes。

本章为 BookHub 编写生产可用的多阶段 `Dockerfile`、生产配置 `config/prod.toml`、完整的 `docker-compose.yml`（应用 + PostgreSQL + Redis + Jaeger + Prometheus + Grafana）以及 Kubernetes 部署清单。

## 本章目标

- 编写多阶段 Rust Dockerfile：依赖编译、release 构建、最小运行镜像、非 root 用户、健康检查
- 理解镜像构建上下文、`.dockerignore`、`--locked` 与构建缓存优化思路
- 用 `config/prod.toml` + 环境变量 injected secrets 管理容器配置，并与第 26 章的生产校验联动
- 用 Docker Compose 编排完整 BookHub 栈：健康依赖、持久化卷、Prometheus 抓取目标切换为服务名
- 掌握数据库迁移在容器/多副本环境下的策略（迁移不可变、advisory lock、发布前 Job）
- 编写 Kubernetes Deployment / Service / Ingress 清单：探针、资源限制、安全上下文、滚动更新
- 了解镜像体积与安全优化、部署检查清单

## 本章对应代码

| 文件 | 说明 |
|---|---|
| `code/Dockerfile` | 多阶段构建：`rust:1-slim-bookworm` 构建 → `debian:bookworm-slim` 运行，非 root（uid 10001） |
| `code/.dockerignore` | 排除 `target/`、测试、上传文件等，减小上下文 |
| `bookhub/config/prod.toml` | 生产/容器配置：监听 `0.0.0.0:3000`、Compose 服务名连接地址、上传目录、CORS 域名 |
| `bookhub/docker-compose.yml` | 新增 `app` 服务、上传卷；移除宿主机网关依赖；完整栈一键启动 |
| `bookhub/deploy/prometheus.yml` | 抓取目标由 `host.docker.internal:3000` 改为 Compose 服务名 `app:3000` |
| `bookhub/deploy/k8s/deployment.yaml` | K8s Deployment：2 副本、滚动更新、探针、资源限制、只读根文件系统 |
| `bookhub/deploy/k8s/service.yaml` | ClusterIP Service |
| `bookhub/deploy/k8s/ingress.yaml` | Nginx Ingress + TLS + 请求体大小限制 |
| `bookhub/.env.example` | 增加 `BOOKHUB_JWT_SECRET` 提示 |

## 27.1 容器化原则

| 原则 | 说明 | BookHub 的落地 |
|---|---|---|
| 单一职责进程 | 一个容器一个主进程，日志输出到 stdout/stderr | 仅启动 `bookhub`，JSON 日志直接输出，不写日志文件 |
| 不可变镜像 | 构建产物即部署产物，不在容器内改代码 | 多阶段构建，镜像只含 release 二进制与配置文件 |
| 最小镜像 | 只装运行时必需依赖 | builder 阶段含完整工具链，runtime 仅 `debian:bookworm-slim` + curl + ca-certificates |
| 非 root 运行 | 容器逃逸 / 文件权限防护 | 创建 `bookhub` 用户（uid 10001），`USER bookhub` |
| 配置外置 | 镜像不含密钥，环境变量/Secret 注入 | `prod.toml` 无密钥，`BOOKHUB__AUTH__JWT_SECRET` 从环境注入 |
| 优雅停机 | 正确响应 SIGTERM | 第 9、23 章实现：停止接收新请求、取消后台任务、冲刷 OTel span；作为 PID 1 由 ENTRYPOINT 启动，信号直达 |
| 可观测 | 健康探针、指标、日志、追踪 | `/health/live`、`/health/ready`、`/metrics`、JSON 日志、OTLP→Jaeger |
| 无状态 | 实例可水平扩展 | 业务状态在 PostgreSQL / Redis；唯一本地状态是上传目录（见 27.6 的共享存储说明） |

## 27.2 多阶段 Dockerfile

构建上下文必须是 **workspace 根目录 `code/`**，因为 BookHub 是 Cargo workspace 的成员，`Cargo.toml` 引用了根 manifest、`Cargo.lock` 与 `snippets/*` 成员。`code/Dockerfile`：

```dockerfile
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
```

逐段说明：

1. **builder 阶段**
   - 使用官方 Rust slim 镜像（含完整工具链与 `gcc` 等链接依赖，但比非 slim 小很多）；生产实际项目建议固定为具体版本标签甚至 digest；
   - `COPY . .` 复制 workspace 源码；`cargo build --locked --release -p bookhub` 只构建 BookHub，使用 `Cargo.lock` 锁定依赖版本，执行第 25 章配置的 `[profile.release]`（thin LTO、单 codegen-unit、strip）；
   - 第 23 章的 `sqlx::migrate!("./migrations")` 在**编译期**把迁移 SQL 嵌入二进制，因此运行镜像不需要 `migrations/` 目录；
2. **runtime 阶段**
   - 只复制 `target/release/bookhub` 二进制与 `bookhub/config` 配置目录；
   - 安装 `curl` 供 HEALTHCHECK 使用、`ca-certificates` 供未来 HTTPS 出站；
   - 创建系统用户 `bookhub`（uid 10001），创建 `/app/uploads` 并赋予属主，最后 `USER bookhub`；
   - 设置默认环境变量：`BOOKHUB_ENV=prod` 触发加载 `config/prod.toml`，`LOG_FORMAT=json` 输出结构化日志；
   - `ENTRYPOINT ["bookhub"]`（exec 形式）：二进制成为 PID 1，直接接收 `SIGTERM`，优雅停机逻辑生效；若用 shell 形式会把信号发给 shell 导致进程被强杀。
3. **HEALTHCHECK**
   - 使用 **`/health/live`** 而不是 `/health/ready`：数据库短暂抖动不应导致 Docker/K8s 重启容器（第 22 章原则）。

配套 `code/.dockerignore`：

```text
target/
.git/
.gitignore
book/
**/*.md
bookhub/.env
bookhub/tests/
bookhub/benches/
bookhub/deploy/
bookhub/docker-compose.yml
**/proptest-regressions/
```

排除巨大的 `target/`、测试、文档与本地 `.env`，避免把开发机文件与密钥打进构建上下文。

### 27.2.1 构建与单独运行

```bash
cd code
docker build -t bookhub:local -f Dockerfile .
docker images bookhub:local

# 单独运行（连接外部数据库/Redis 时覆盖配置）
docker run --rm -p 3000:3000 \
  -e BOOKHUB__DATABASE__URL=postgres://bookhub:bookhub@host.docker.internal:5432/bookhub \
  -e BOOKHUB__REDIS__URL=redis://host.docker.internal:6379 \
  -e BOOKHUB__AUTH__JWT_SECRET=$(openssl rand -hex 32) \
  bookhub:local
```

> 更快的构建缓存：当前 `COPY . .` 后构建，任意源码改动都会重新编译全部依赖。大型项目通常使用 `cargo-chef` 先根据 `Cargo.toml`/`Cargo.lock` 生成依赖层（`cargo chef prepare` / `cargo chef cook --release`），再复制业务源码编译，充分利用 Docker 层缓存。本书优先保证 Dockerfile 简单可读，不引入额外构建插件。

## 27.3 生产配置：`config/prod.toml` 与 Secret 注入

第 11 章的配置加载顺序是：`default.toml` → `<BOOKHUB_ENV>.toml` → 环境变量 `BOOKHUB__...`。新增 `bookhub/config/prod.toml`：

```toml
# 生产/容器环境配置（由 BOOKHUB_ENV=prod 触发加载，覆盖 default.toml 中同名项）
# 敏感信息（如 auth.jwt_secret）不写入本文件，通过环境变量/Secret 注入：
#   BOOKHUB__AUTH__JWT_SECRET=...
# 若未注入，validate() 会因检测到默认开发密钥而拒绝启动（fail fast）。

[app]
host = "0.0.0.0"
port = 3000
env = "prod"

[database]
url = "postgres://bookhub:bookhub@postgres:5432/bookhub"
max_connections = 20

[redis]
url = "redis://redis:6379"

[cors]
# 生产前端域名；本地 Compose 演示额外保留 5173，按实际环境覆盖
allowed_origins = ["https://bookhub.example.com", "http://localhost:5173"]

[storage]
uploads_dir = "/app/uploads"
```

关键变化：

- **`host = "0.0.0.0"`**：默认配置是 `127.0.0.1`，在容器内只监听回环地址会导致端口映射后宿主机无法访问，这是容器化最常见的坑之一；
- **服务名地址**：Compose 内部通过 DNS 服务名 `postgres`、`redis` 访问依赖，不需要宿主机端口；
- **`app.env = "prod"`**：触发第 26 章生产校验（禁止默认 JWT 密钥、禁止通配符 CORS、启用 HSTS）与日志/环境标记；
- **不包含 `jwt_secret`**：继承 `default.toml` 的开发默认值，若未通过环境变量覆盖，`validate()` 启动即失败；本地 Compose 在 `environment` 中注入一个演示用非默认值（README 中提醒生产必须替换）。

> 如果喜欢完全用环境变量管理生产配置，也可以删除 `prod.toml`，全部通过 `BOOKHUB__SECTION__KEY` 覆盖；`prod.toml` 的好处是把非敏感默认值（监听地址、服务名、上传目录）固化进镜像，Secret 只保留在环境中。

## 27.4 完整 Docker Compose 编排

`bookhub/docker-compose.yml` 现在包含 6 个服务：

```yaml
services:
  app:
    build:
      context: ..
      dockerfile: Dockerfile
    image: bookhub:local
    environment:
      BOOKHUB_ENV: prod
      # 仅本地 Compose 演示值；生产必须通过 Secret 注入独立强随机密钥
      BOOKHUB__AUTH__JWT_SECRET: ${BOOKHUB_JWT_SECRET:-local-compose-secret-change-me-0123456789abcdef}
      LOG_FORMAT: json
      OTEL_EXPORTER_OTLP_ENDPOINT: http://jaeger:4318
      RUST_LOG: bookhub=info,tower_http=info
    ports:
      - "3000:3000"
    volumes:
      - bookhub_uploads:/app/uploads
    depends_on:
      postgres:
        condition: service_healthy
      redis:
        condition: service_healthy
    healthcheck:
      test: ["CMD", "curl", "-fsS", "http://127.0.0.1:3000/health/live"]
      interval: 10s
      timeout: 3s
      retries: 5
      start_period: 20s

  # postgres / redis / jaeger / prometheus / grafana 配置同第 22 章（略）

volumes:
  bookhub_pgdata:
  bookhub_uploads:
```

编排要点：

- **`depends_on` + `condition: service_healthy`**：等待 PostgreSQL 与 Redis 健康检查通过后再启动应用，避免启动时数据库未就绪导致迁移失败退出；
- **构建上下文**：`context: ..` 指向 `code/`，`dockerfile: Dockerfile` 使用根 Dockerfile；
- **上传目录持久化**：命名卷 `bookhub_uploads` 挂载到 `/app/uploads`，容器重建后封面不丢；
- **OTel 地址使用服务名**：`http://jaeger:4318`，应用在 Compose 网络内直接上报 OTLP；
- **Prometheus 抓取目标更新**：`bookhub/deploy/prometheus.yml` 中 `targets` 从 `host.docker.internal:3000` 改为 `app:3000`，并移除了 `extra_hosts` 宿主机网关配置（第 22 章的注释在此兑现）；
- **Grafana / Jaeger / Prometheus 端口**仍然暴露给宿主机便于本地查看；生产部署不要暴露这些管理端口（第 26 章）。

### 27.4.1 启动与验证

```bash
cd code/bookhub

# 可选：在 .env 中提供自定义 JWT 密钥（否则使用本地演示默认值）
# echo "BOOKHUB_JWT_SECRET=$(openssl rand -hex 32)" >> .env

# 校验编排文件、构建镜像并启动全部服务
docker compose config
docker compose up -d --build

# 查看状态与日志
docker compose ps
docker compose logs -f app

# 冒烟检查
curl -fsS http://localhost:3000/health/live
curl -fsS http://localhost:3000/health/ready
curl -fsS http://localhost:3000/metrics | head -5

# 观测入口
# Swagger UI: http://localhost:3000/swagger-ui/
# Jaeger:     http://localhost:16686
# Prometheus: http://localhost:9090/targets   （应看到 app:3000 为 UP）
# Grafana:    http://localhost:3001           （admin / admin）
```

预期日志（JSON 格式）：

```json
{"timestamp":"2026-12-31T12:20:01.000Z","level":"INFO","message":"数据库连接就绪，迁移已应用","target":"bookhub"}
{"timestamp":"2026-12-31T12:20:01.010Z","level":"INFO","message":"Redis 连接就绪","target":"bookhub"}
{"timestamp":"2026-12-31T12:20:01.020Z","level":"INFO","message":"BookHub 已启动：http://0.0.0.0:3000/health/live","addr":"0.0.0.0:3000","env":"prod","target":"bookhub"}
{"timestamp":"2026-12-31T12:20:01.030Z","level":"INFO","message":"后台任务循环已启动","job":"overdue_scan","interval_secs":60,"target":"bookhub::jobs::scheduler"}
```

其他常用命令：

```bash
docker compose logs -f app            # 跟踪应用日志
docker compose restart app            # 重启应用
docker compose stop app               # 停止应用（验证优雅停机日志）
docker compose down                   # 停止并删除容器（保留具名卷数据）
docker compose down -v                # 连同数据卷一起删除（慎用！会清空数据库与上传文件）
```

> 说明：本机验证了 `docker compose config` 语法与生产模式 `bookhub` 直接运行（`BOOKHUB_ENV=prod` 加载 `prod.toml`，安全头含 HSTS、迁移 `0003` 正常应用）。实际镜像构建依赖网络拉取基础镜像与 crates 索引，首次构建耗时较长（需要编译全部 release 依赖）。

## 27.5 数据库迁移策略

BookHub 使用 sqlx 迁移，迁移文件已具备良好约束：

1. **迁移不可变**：已发布的迁移（`0001_init.sql`、`0002_fine_bigint.sql`、`0003_perf_indexes.sql`）禁止修改历史内容；修正类型/加索引都通过新增编号迁移完成（第 16 章修复 `overdue_fine_cents` 类型就是新增 `0002`，第 25 章加索引新增 `0003`）；
2. **编译期嵌入**：`sqlx::migrate!("./migrations")` 把迁移嵌入二进制并在启动时执行，镜像无需携带 SQL 文件；
3. **并发安全**：sqlx 的 PostgreSQL 迁移器在迁移期间获取数据库级 advisory lock，多副本同时启动时会串行执行迁移，不会互相踩踏；
4. **幂等 DDL**：新增索引使用 `CREATE INDEX IF NOT EXISTS`、扩展 `CREATE EXTENSION IF NOT EXISTS`，降低人工干预/重跑风险；
5. **失败即退出**：`main` 中迁移失败直接退出进程（非零状态码），由容器编排重启或暴露给发布流水线。

生产发布建议：

- **大表 DDL 谨慎**：`CREATE INDEX` 在 PostgreSQL 中默认会阻塞写入（`CREATE INDEX CONCURRENTLY` 不阻塞但不能再事务内执行，也不能直接放进 sqlx 迁移事务中；超大表应单独安排维护窗口或手工执行 CONCURRENTLY）；
- **向后兼容的 Expand-Contract**：
  1. 先加新列/新表（允许 NULL 或带默认值）→ 发布兼容新旧结构的应用；
  2. 数据回填（后台任务分批）；
  3. 切换读写到新结构 → 再删除旧列（放到下个版本）。
- **发布前备份**：`pg_dump` 或云数据库快照；迁移前在预发环境用接近生产的数据量演练，记录锁表时间；
- **独立迁移 Job（进阶）**：当迁移耗时长或 DDL 锁影响启动探针时，把迁移从应用启动流程拆出（如 `bookhub migrate` 子命令 + K8s Job/Argo CD PreSync），应用只负责服务。当前 BookHub 的迁移轻量、启动即迁移足够，但这是规模化后的明确演进方向。

## 27.6 Kubernetes 部署要点

Compose 适合单机开发与演示；生产编排通常用 Kubernetes。本章提供 `bookhub/deploy/k8s/` 下的三份核心清单。

### 27.6.1 Deployment

```yaml
apiVersion: apps/v1
kind: Deployment
metadata:
  name: bookhub
  labels:
    app.kubernetes.io/name: bookhub
spec:
  replicas: 2
  revisionHistoryLimit: 5
  selector:
    matchLabels:
      app.kubernetes.io/name: bookhub
  strategy:
    type: RollingUpdate
    rollingUpdate:
      maxUnavailable: 0
      maxSurge: 1
  template:
    metadata:
      labels:
        app.kubernetes.io/name: bookhub
    spec:
      # 镜像中的 bookhub 用户 uid=10001；只读根文件系统 + 可写上传卷
      securityContext:
        runAsNonRoot: true
        runAsUser: 10001
        runAsGroup: 10001
        fsGroup: 10001
      containers:
        - name: bookhub
          image: ghcr.io/example/bookhub:1.0.0
          imagePullPolicy: IfNotPresent
          ports:
            - name: http
              containerPort: 3000
          env:
            - name: BOOKHUB_ENV
              value: prod
            - name: LOG_FORMAT
              value: json
            - name: RUST_LOG
              value: bookhub=info,tower_http=info
            - name: OTEL_EXPORTER_OTLP_ENDPOINT
              value: http://jaeger-collector:4318
            - name: BOOKHUB__DATABASE__URL
              valueFrom:
                secretKeyRef:
                  name: bookhub-secrets
                  key: database-url
            - name: BOOKHUB__REDIS__URL
              value: redis://redis:6379
            - name: BOOKHUB__AUTH__JWT_SECRET
              valueFrom:
                secretKeyRef:
                  name: bookhub-secrets
                  key: jwt-secret
          securityContext:
            allowPrivilegeEscalation: false
            readOnlyRootFilesystem: true
            capabilities:
              drop: ["ALL"]
          resources:
            requests:
              cpu: 250m
              memory: 256Mi
            limits:
              cpu: "1"
              memory: 512Mi
          startupProbe:
            httpGet:
              path: /health/live
              port: http
            periodSeconds: 2
            failureThreshold: 30
          livenessProbe:
            httpGet:
              path: /health/live
              port: http
            periodSeconds: 10
            failureThreshold: 3
          readinessProbe:
            httpGet:
              path: /health/ready
              port: http
            periodSeconds: 5
            failureThreshold: 2
          volumeMounts:
            - name: uploads
              mountPath: /app/uploads
      volumes:
        - name: uploads
          emptyDir: {}
```

K8s 特有设计点：

- **滚动更新 `maxUnavailable: 0, maxSurge: 1`**：先拉起新 Pod 并通过 readiness 探针后才终止旧 Pod，实现零中断；配合应用优雅停机（接收 SIGTERM 后等待在途请求、取消后台任务、冲刷 span）；
- **三种探针职责分离**：
  - `startupProbe`：给启动迁移与依赖连接留足时间（最长约 60s），避免慢启动被 liveness 误杀；
  - `livenessProbe` 指向 `/health/live`（不依赖外部组件），**绝不能指向 `/health/ready`**，否则数据库抖动会引发所有 Pod 重启雪崩；
  - `readinessProbe` 指向 `/health/ready`，依赖不可用时把 Pod 摘出 Service 流量；
- **安全上下文**：非 root、禁止提权、只读根文件系统、丢弃全部 Linux capabilities（`securityContext`），只有挂载卷可写；
- **资源 requests/limits**：避免过度申请或 OOM；Rust 服务常驻内存通常 30~100MB，按压测结果调整；
- **Secret 注入**：`BOOKHUB__DATABASE__URL`、`BOOKHUB__AUTH__JWT_SECRET` 来自 `bookhub-secrets`；创建示例：

```bash
kubectl create namespace bookhub
kubectl -n bookhub create secret generic bookhub-secrets \
  --from-literal=database-url='postgres://bookhub:<强密码>@postgres:5432/bookhub' \
  --from-literal=jwt-secret="$(openssl rand -hex 32)"
```

- **存储注意**：示例中上传目录用 `emptyDir`，Pod 重建会丢失且多副本之间不共享。生产应二选一：
  - 把封面上传到对象存储（S3/OSS/MinIO），数据库只存 URL——推荐；
  - 使用 `ReadWriteMany` 共享文件系统（NFS/CephFS）挂载 `/app/uploads`。

### 27.6.2 Service 与 Ingress

`service.yaml` 创建 ClusterIP Service（80 → 容器 3000，命名端口 `http`）；`ingress.yaml` 配置 Nginx Ingress：

```yaml
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: bookhub
  annotations:
    nginx.ingress.kubernetes.io/proxy-body-size: 2m
spec:
  ingressClassName: nginx
  tls:
    - hosts:
        - bookhub.example.com
      secretName: bookhub-tls
  rules:
    - host: bookhub.example.com
      http:
        paths:
          - path: /
            pathType: Prefix
            backend:
              service:
                name: bookhub
                port:
                  name: http
```

注意：

- `proxy-body-size: 2m` 与应用的 2MB 请求体限制对齐；
- TLS 在 Ingress 终止，Ingress 到 Pod 走集群内网络；应用仍需信任 Ingress 转发的 `X-Forwarded-For`（Ingress Controller 默认会设置/追加，需确认其行为满足第 26 章限流 IP 信任边界）；
- 生产应通过证书管理器（cert-manager）自动签发续期 TLS 证书。

部署命令：

```bash
kubectl apply -k bookhub/deploy/k8s   # 或逐个 apply -f
kubectl -n bookhub rollout status deployment/bookhub
kubectl -n bookhub rollout undo deployment/bookhub   # 回滚
```

### 27.6.3 K8s 中的后台任务与观测栈

- **后台任务**：第 23 章的三任务在**每个副本**都会启动调度循环，通过 PostgreSQL 事务级咨询锁保证同一时刻只有一个副本真正执行逾期扫描/预约清理/统计聚合。因此 2 个副本不会重复处理，无需单独部署单例 CronJob；如果未来任务执行频率很高或很耗资源，可以拆分为独立 Deployment（`replicas: 1` + 相同镜像、关闭 HTTP 或使用专门入口）或 K8s CronJob；
- **Prometheus 服务发现**：K8s 中通常用 `ServiceMonitor` / pod annotation `prometheus.io/scrape: "true"` 发现 Pod 抓取 `/metrics`，或部署 Prometheus Operator；`/metrics` 应仅集群内可达（不要经 Ingress 暴露）；
- **日志**：JSON 日志输出到 stdout，由 DaemonSet（Fluent Bit / Vector / Promtail）采集到 Loki/ELK；
- **链路**：`OTEL_EXPORTER_OTLP_ENDPOINT` 指向集群内 OTel Collector / Jaeger Collector；
- **HPA**：基于 CPU/内存或自定义 QPS/P95 指标扩缩容；应用本身无状态（除上传目录），扩缩容安全；配合 `PodDisruptionBudget`（`minAvailable: 1`）防止节点维护时全部副本同时终止；
- **`terminationGracePeriodSeconds`**：默认 30s，大于应用全局请求超时 10s，保证在途请求与后台任务有机会完成优雅退出。

## 27.7 镜像安全与体积优化

- **固定基础镜像版本/digest**：生产用 `rust:1.x.y-slim-bookworm@sha256:...` 与 `debian:bookworm-slim@sha256:...`，避免上游标签漂移；定期重建获取安全补丁；
- **进一步减小体积**：
  - runtime 可用 `gcr.io/distroless/cc-debian12` 或 `debian:bookworm-slim` 不安装多余包；Rust 静态链接 `x86_64-unknown-linux-musl` 可放入 `scratch`/distroless，但注意 DNS/证书与 glibc 兼容；BookHub 依赖纯 Rust TLS（rustls）与 Argon2，无系统 OpenSSL 依赖，裁剪空间较大；
  - 检查镜像层：`docker history bookhub:local`、`docker image inspect bookhub:local --format '{{.Size}}'`，避免把源码、测试数据、密钥留在任一层（多阶段只 COPY 二进制与配置）；
- **镜像扫描**：`trivy image bookhub:local` 或 CI 中集成镜像扫描（第 28 章）；
- **非 root + 只读根文件系统 + drop capabilities**：Docker Compose 可进一步加 `read_only: true`、`tmpfs: /tmp`、`security_opt: ["no-new-privileges:true"]`、`user: "10001:10001"`（镜像已设 USER）；K8s 清单已配置；
- **不在镜像中放 `.env`**：`.dockerignore` 已排除 `bookhub/.env`；构建过程中不执行 `COPY` 敏感文件；
- **SBOM**：`docker buildx build --sbom=true` 或 `cargo cyclonedx` 生成软件物料清单，便于漏洞响应。

## 27.8 部署检查清单

```text
镜像与配置
□ 镜像使用具体版本/摘要，非 latest；非 root 用户运行；不含密钥与测试文件
□ BOOKHUB_ENV=prod，prod.toml 监听 0.0.0.0，连接地址指向集群内服务名
□ JWT 密钥、数据库密码来自 Secret；生产校验通过（无默认密钥、CORS 无 *）
□ 配置覆盖语法正确：BOOKHUB__SECTION__KEY（双下划线）

数据库与迁移
□ 已备份数据库；迁移文件未修改历史版本
□ 大表 DDL 评估锁表时间（必要时 CONCURRENTLY / 维护窗口）
□ 多副本迁移并发安全（sqlx advisory lock）或拆分为独立迁移 Job

网络与流量
□ /health/live 仅用于 liveness，/health/ready 用于 readiness 与 LB 摘流
□ 路由/Service/Ingress 配置正确，proxy-body-size 与 2MB 限制对齐
□ CORS 白名单包含真实前端域名；HTTPS + HSTS 生效
□ Swagger UI、/metrics、Prometheus/Grafana/Jaeger 不对公网开放或已加认证

运行与运维
□ 镜像/容器资源 limits 与 GOMEMLIMIT 无关但需关注 Rust 内存上限与 CPU
□ 优雅停机：terminationGracePeriodSeconds > 10s；SIGTERM 日志正常退出
□ 日志 JSON 接入采集系统；指标被抓取；OTLP 可达
□ 上传文件存储方案支持多副本共享（对象存储或 RWX 卷）
□ 后台任务在多副本下由 PG 咨询锁防重入（已验证）
□ 监控告警与回滚方案（镜像版本、kubectl rollout undo / compose 回退）
```

## C++ 开发者对照

| 主题 | C++ 常见做法 | Rust / BookHub 做法 |
|---|---|---|
| 构建镜像 | 多阶段 CMake/vcpkg 编译，或静态链接到 distroless | Cargo workspace + 多阶段 Dockerfile；`--locked --release`；sqlx 迁移编译期嵌入 |
| 运行时依赖 | 动态链接 libstdc++/OpenSSL/glibc，需在 runtime 镜像匹配 | Rust 默认静态链接标准库与大多数 crate；BookHub 纯 Rust TLS，无 OpenSSL 系统依赖 |
| 依赖缓存 | vcpkg/ccache 缓存层 | `COPY . .` 简单构建；进阶用 cargo-chef 拆依赖层 |
| 配置与密钥 | 配置文件 + 环境变量 / systemd EnvironmentFile | `default.toml` + `<env>.toml` + `BOOKHUB__` 环境覆盖 + K8s Secret |
| 健康检查 | 自写 HTTP 探针或脚本 | axum `/health/live`、`/health/ready`，Docker HEALTHCHECK / K8s probes |
| 优雅停机 | 信号处理器 + 等待线程池 | Tokio + `with_graceful_shutdown` + `CancellationToken` + OTel guard（第 9/22/23 章） |
| 编排 | systemd unit / 手写部署脚本 / supervisord | Docker Compose（单机）与 Kubernetes Deployment/Service/Ingress |
| 后台任务多实例 | 外部锁文件/数据库锁/ZooKeeper 选主 | PostgreSQL 事务级咨询锁，天然多副本安全（第 23 章） |
| 镜像安全 | 非 root、只读根文件系统、最小基础镜像、Trivy 扫描 | 同样原则；多阶段只保留二进制与配置；K8s securityContext 加固 |

心智转换：容器并没有改变后端部署的核心问题——配置与密钥分离、优雅停机、健康探针区分 liveness/readiness、状态（上传文件、数据库）放在容器之外、多副本注意任务互斥与迁移安全。Rust 的静态链接、单二进制与编译期嵌入迁移让镜像更简单；`ENTRYPOINT` exec 形式 + Tokio 信号处理让 PID 1 的优雅停机行为可靠。

## 常见坑

1. **容器内监听 `127.0.0.1`**：默认配置适合本机，容器里必须 `0.0.0.0`（`prod.toml` 已设置），否则宿主机/Service 访问被拒绝连接。
2. **liveness 探针用了 `/health/ready`**：数据库或 Redis 抖动时所有 Pod 同时被判定不健康并重启，故障放大成雪崩；liveness 永远只检查进程自身，readiness 才检查依赖。
3. **shell 形式 ENTRYPOINT / 忽略 SIGTERM**：`ENTRYPOINT bookhub`（无方括号）会让 `/bin/sh` 成为 PID 1，SIGTERM 不一定转发给子进程，容器被强制 SIGKILL、在途请求与 span 丢失。使用 exec 形式并确保进程响应 SIGTERM。
4. **把密钥写进 Dockerfile / 镜像层 / 仓库**：`ENV JWT_SECRET=...`、`COPY .env` 都会留在镜像历史中；Secret 只通过运行时环境变量或 Secret 挂载注入，`.dockerignore` 排除 `.env`。
5. **以 root 运行容器**：容器逃逸或挂载卷权限风险；创建专用低权限用户并 `USER`，K8s 配 `runAsNonRoot`、`readOnlyRootFilesystem`、`drop ALL` capabilities。
6. **构建上下文包含 `target/`**：几百 MB~几 GB 的编译产物上传给 Docker daemon，构建极慢甚至爆磁盘；`.dockerignore` 必须排除。
7. **迁移文件需要复制到运行镜像**：`sqlx::migrate!` 编译期嵌入，不需要；但如果使用运行时读取迁移文件的方式（`Migrator::new(Path::new(...))`）则必须复制，两种方式不要混用。
8. **试图修改已发布迁移**：修改 `0001` 会导致已部署环境校验和不匹配/行为漂移；修正一律新增迁移文件。
9. **多副本部署但上传目录用 emptyDir**：A 副本上传的封面在 B 副本返回 404，Pod 重建文件全部丢失；生产用对象存储或 RWX 共享卷；本地 Compose 用命名卷单实例没问题。
10. **Prometheus 抓不到容器的 `/metrics`**：容器内 `localhost` 指向容器自己；Compose 中抓取目标应为服务名 `app:3000`，K8s 中用 ServiceMonitor/Pod 注解发现，不要写 `host.docker.internal` 到生产配置。
11. **忘记 `depends_on` 健康条件**：数据库容器启动了但还没初始化完，应用立即启动迁移失败退出，靠重启循环碰运气；用 `condition: service_healthy` 或应用内有限重试（`db::ping` + migrate 重试）。
12. **生产校验拦住了启动却以为是 Bug**：第 26 章的生产校验要求非默认 JWT 密钥与无 `*` CORS，首次 `BOOKHUB_ENV=prod` 运行必须按提示注入 Secret；这是设计使然（fail fast）。
13. **Compose 中 `BOOKHUB__...` 双下划线写错**：例如 `BOOKHUB_APP__PORT` 不会生效；正确格式是 `BOOKHUB__APP__PORT`（第 11 章已踩坑修正）。
14. **`docker compose down -v` 清空数据卷**：`-v` 会删除数据库与上传卷；生产/重要本地数据执行前确认备份，日常停止用 `docker compose stop` 或 `down`（不带 `-v`）。
15. **镜像使用 `latest` 标签**：不可复现且回滚困难；每次发布使用语义化版本或 git sha 标签，K8s 用 `imagePullPolicy: IfNotPresent` 配合不可变标签。

## 小结与练习

本章为 BookHub 补齐了从开发到生产的交付链路：

- **多阶段 Dockerfile**：`rust:1-slim-bookworm` 构建 release 二进制，`debian:bookworm-slim` 最小运行镜像，非 root 用户（uid 10001），内置基于 `/health/live` 的 HEALTHCHECK，exec 形式 ENTRYPOINT 保证信号直达；
- **生产配置 `prod.toml`**：监听 `0.0.0.0`、Compose 服务名连接地址、上传目录、CORS 域名；密钥不落盘，由环境变量/Secret 注入，第 26 章生产校验在启动时拦截默认值；
- **完整 Compose 编排**：app + postgres + redis + jaeger + prometheus + grafana，健康依赖、命名上传卷、Prometheus 抓取目标改为 `app:3000`；
- **迁移策略**：迁移不可变、编译期嵌入、sqlx advisory lock 多副本安全、大表 DDL 与 Expand-Contract 建议；
- **Kubernetes 清单**：Deployment（2 副本、滚动更新、startup/liveness/readiness 探针、资源限制、安全上下文、Secret 注入）、Service、Ingress（TLS、`proxy-body-size: 2m`）；
- **部署检查清单**与 15 条实战坑。

练习：

1. 在 `bookhub/docker-compose.yml` 的 `app` 服务上补充 `read_only: true`、`tmpfs: /tmp`、`security_opt: ["no-new-privileges:true"]`，验证应用、上传（挂载卷）与优雅停机仍正常。
2. 为 BookHub 增加一个 `--migrate-only` 子命令（解析 `std::env::args`），使其可在 K8s Job 或 CI 发布阶段先执行迁移再滚动更新；讨论如何与现有启动时迁移兼容。
3. 把上传封面改为对象存储（如 MinIO/S3 兼容 API）或抽象 `Storage` trait 提供本地与 S3 两种实现，解决多副本共享问题；列出需要修改的模块与配置项。
4. 将 Dockerfile 改写为使用 `cargo-chef` 的缓存版本，测量修改一行业务代码后的重新构建时间差异；再尝试 distroless runtime（或 musl 静态构建）并对比镜像大小与运行行为。
5. 为 K8s 清单增加 `PodDisruptionBudget`（`minAvailable: 1`）、`HorizontalPodAutoscaler`（CPU 70%）与 NetworkPolicy（只允许 Ingress 访问 3000、只允许 app 访问 Postgres/Redis），并用 `kubectl apply --dry-run=server` 或 kind/minikube 验证。
6. 模拟一次滚动发布：用 Compose 构建两个版本镜像并依次重启 `app`，同时用 oha 持续压测 `/health/ready` 与 `/api/v1/books/hot`，观察是否出现 5xx 与连接拒绝，验证优雅停机参数（`terminationGracePeriodSeconds` / compose `stop_grace_period`）的作用。

下一章进入 **CI/CD**：用 GitHub Actions 把格式检查、Clippy、测试（带 PostgreSQL/Redis 服务）、依赖审计、覆盖率与 Docker 镜像构建串成流水线，并提供 `justfile` 统一本地与 CI 命令。
