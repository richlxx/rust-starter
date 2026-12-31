# 附录 E 常见问题与踩坑 FAQ

本附录按主题收集全书开发与验证过程中实际遇到、读者最可能复现的问题。每条给出**现象 → 原因 → 解决**，可当作排障手册按需查阅。

## E.1 环境、配置与启动

**Q1：启动报 `加载配置失败：configuration file "config/default.toml" not found`。**

- 原因：`config` 按**当前工作目录**查找 `config/default.toml`，而从 `code/` 执行 `cargo run -p bookhub` 时工作目录是 `code/`。
- 解决：`cd code/bookhub && cargo run -p bookhub`；或设置 `BOOKHUB_CONFIG_DIR=/data/.../code/bookhub/config`；仓库根 `just run` 已处理工作目录。测试中 `BOOKHUB_CONFIG_DIR` 缺省回退到 `CARGO_MANIFEST_DIR/config`。

**Q2：环境变量覆盖不生效，例如 `BOOKHUB_APP_PORT=4000` 没变化。**

- 原因：嵌套配置使用**双下划线**分隔层级，且前缀为 `BOOKHUB`。
- 解决：`BOOKHUB__APP__PORT=4000`、`BOOKHUB__DATABASE__URL=...`、`BOOKHUB__RATE_LIMIT__AUTH_LIMIT=1000`。注意 `BOOKHUB_ENV`（选环境文件）是单下划线，且为 `dev` / `prod` 等文件名，不是配置项。

**Q3：`BOOKHUB_ENV=prod` 启动直接失败，提示 JWT 密钥或 CORS 不合法。**

- 原因：`config::validate` 在生产环境拒绝默认开发 JWT 密钥和 `allowed_origins = ["*"]`，这是第 26 章刻意加的安全门禁。
- 解决：通过 `BOOKHUB__AUTH__JWT_SECRET=<至少 32 字节随机串>` 注入密钥，并把 `[cors] allowed_origins` 改为真实前端域名。生产配置 `prod.toml` 中有示例。

**Q4：修改了 `config/default.toml` 但运行结果没变？**

- 检查是否设置了 `BOOKHUB_CONFIG_DIR` 指向其它目录，或进程环境里已有 `BOOKHUB__*` 覆盖（环境变量优先级最高）。覆盖顺序：`default.toml → <env>.toml → BOOKHUB__* 环境变量 → .env`（`.env` 只补充未设置的进程变量）。

**Q5：`.env` 没被读取。**

- `.env` 由 `dotenvy` 加载，不覆盖已存在的环境变量；确认在 `code/bookhub` 下启动，或手动 `source .env` / 在 shell 中 export。

## E.2 数据库与 SQLx

**Q6：`sqlx::test` 报错说需要 `DATABASE_URL` 或无法建库。**

- 原因：`#[sqlx::test]` 会连接 `DATABASE_URL` 指向的 PostgreSQL，并为每个测试创建/销毁临时数据库，需要用户有 `CREATEDB` 权限（Compose 中 `bookhub` 是 superuser）。
- 解决：`DATABASE_URL=postgres://bookhub:bookhub@localhost:5432/bookhub cargo test -p bookhub`。不要指向生产库；测试结束会清理临时库，但异常中断可能留下 `_sqlx_test_*` 库，可手工删除。

**Q7：`sqlx::test` 测试之间 Redis 数据互相污染。**

- 原因：`sqlx::test` 只隔离 PostgreSQL；Redis 是共享实例。缓存、限流、幂等、刷新令牌键在测试间可能残留。
- 解决（第 24 章做法）：测试配置把限流阈值放宽（如 10 万/秒）；用随机身份/独立 IP 头（`X-Forwarded-For`）隔离限流桶；对刷新/幂等/缓存测试使用唯一随机 key；必要时测试开头清理 `bookhub:*` 前缀键。

**Q8：迁移文件改了以后启动报校验和不一致（checksum mismatch）。**

- 原因：sqlx 把每个迁移文件的 SHA-384 校验和记在 `_sqlx_migrations`，已执行的迁移被修改会被拒绝。
- 解决：已发布的迁移**不可修改**，结构变更新增 `0002_...sql`、`0003_...sql`；本地开发可重置数据库卷（`docker compose down -v`）后重新迁移。

**Q9：`loans.overdue_fine_cents` 查询时报类型不匹配（`INT4` vs `INT8`）。**

- 原因：迁移里该列最初是 `INTEGER`，而 Rust 侧结构体/聚合使用 `i64`，sqlx 运行期查询（非宏）解码会报 `mismatched types; Rust type i64 is not compatible with SQL type INT4`。
- 解决：第 16 章新增迁移 `0002_fine_bigint.sql` 改为 `BIGINT`；金额与计数在 SQL 聚合（如 `COUNT(*)`）处显式 `::int` / `::bigint` 对齐 Rust 类型。

**Q10：PostgreSQL 报 `could not serialize access` / 死锁 `deadlock detected`。**

- 原因：多个事务以不同顺序获取锁（例如借书先锁用户再锁图书，而另一个流程只锁图书后就尝试锁用户行）。
- 解决：遵守附录 C.4 的全局锁顺序（用户 → 图书 → 预约/副本/借阅行）；定时任务按 `book_id` 排序逐个加锁；使用 `FOR UPDATE SKIP LOCKED` 让并发事务跳过已锁副本；重试冲突（23505/40001/40P01）映射为业务 409 或由客户端重试。

**Q11：`Query<T>` 提取器反序列化失败，提示 `#[serde(flatten)]` 不支持。**

- 原因：axum 的 `Query` 底层使用 `serde_urlencoded`，不支持 flatten/嵌套结构。
- 解决：分页字段在查询 DTO 中平铺声明（如 `BookListQuery` 直接含 `page`、`page_size`），再用 `query.pagination()` 构造通用 `PageQuery`。

**Q12：`UPDATE ... SET col = ...` 后返回 `None` 或没有更新行？**

- 常见原因：`sqlx::query(...).execute(&pool).await?` 返回 `PgQueryResult`，用 `rows_affected()` 判断是否存在；`fetch_optional` 只用于 `RETURNING`。更新为「不改变值」时 `rows_affected` 仍为 1。

**Q13：`sqlx` 离线模式 / 编译期查询宏报需要数据库连接。**

- 本书全部使用运行时 `sqlx::query` / `query_as`（非 `query!` 宏），编译不需要数据库；若引入 `query!` 宏，需要 `DATABASE_URL` 或 `cargo sqlx prepare` 生成的离线数据。

## E.3 Redis 与并发

**Q14：Redis 挂了服务还能用吗？**

- 第 18~20 章的设计是**降级**：缓存读写失败回源数据库；限流 Lua 失败放行并打 warn；幂等记录读写失败降级直接处理；刷新令牌写入失败是硬错误（无法保证一次性）。`/health/ready` 会返回 503，负载均衡摘除实例。

**Q15：限流测试不稳定，明明没超限却 429（或超限了却放行）。**

- 原因：按 IP 的限流桶被其它测试或历史请求占用；`X-Forwarded-For` 未设置导致所有请求共用 `127.0.0.1`。
- 解决：每个用例使用唯一 `X-Forwarded-For`（如随机 IP）；测试配置放宽阈值；窗口键 `bookhub:ratelimit:<scope>:<identity>`，可用 `redis-cli KEYS 'bookhub:ratelimit:*'` 排查。另注意 Argon2 校验较慢（debug 构建尤甚），登录接口在 1 秒窗口内吞吐很低，第 26 章限流测试因此改用 `/auth/refresh`（同样走 auth 通道但不做 Argon2）。

**Q16：幂等键重复提交却被再次执行。**

- 检查：`Idempotency-Key` 是否仅用于写方法、是否 ≤64 位合法字符；同一 key 必须搭配**相同路径和相同请求体**（指纹不同返回 409 `IDEMPOTENCY_KEY_REUSED`）；只有 2xx 响应会被快照（失败会释放占位，允许修改后重试）；24 小时后快照过期。幂等键身份维度是 JWT `sub`（未登录为 IP），换账号/换 IP 不共享。

**Q17：并发借最后一本副本，测试偶尔出现 500？**

- 可能是未处理的唯一冲突。`loans_copy_open_unique` 部分唯一索引冲突 SQLSTATE 为 23505，应在业务层映射为 409 `COPY_ALREADY_BORROWED`（见 `loans::service::map_loan_error`）；用户级、图书级咨询锁应保证同用户/同书串行，若绕过锁直接并发写同副本才会触发该错误。

**Q18：预约不变量被破坏：`ready` 数超过可借副本数。**

- 检查所有改变库存/预约状态的路径是否都在**图书咨询锁**下执行，并在借书、还书、取消预约、定时清理四个入口调用 `expire_overdue_ready` 与 `promote_next_waiting`；`active_ready` 只统计未过期的 `ready`。对应集成测试在 `tests/reservations.rs`。

**Q19：后台任务在多实例部署时重复执行。**

- 原因：没有加分布式锁，或锁是会话级而连接池导致锁未释放。
- 解决：使用事务级咨询锁 `pg_try_advisory_xact_lock(hashtextextended('job:{name}',0))`，返回 `None` 表示其它实例正在跑，本 tick 跳过；锁随事务提交/回滚自动释放（第 23 章）。

## E.4 Rust 与 Axum 编译/运行

**Q20：async fn 里跨 `.await` 持有 `MutexGuard` / `RwLockGuard` / 引用，编译报 `future is not Send`。**

- 原因：`tokio::sync::Mutex` 的 guard 不是 `Send`，或局部变量借用跨越 `.await` 被编入状态机。
- 解决：缩小 guard 作用域（`{ let mut guard = ...; ... }` 在 await 前 drop）；`std::sync::Mutex` 只在同步短临界区使用，禁止跨 await；跨任务共享用 `Arc<tokio::sync::Mutex<_>>` 或 `Arc<RwLock<_>>`；把非 Send 的 `spawn_blocking` 闭包移出异步上下文（如 Argon2）。

**Q21：`tracing_subscriber` 组合类型报错（`Box<dyn Layer<Registry>>` 与 `Layered<...>` 不匹配）。**

- 原因：`Layer` 是对 `S` 泛型的 trait，`Registry` 与 `Layered<...>` 不是同一 `S`；`registry().with(a).with(b)` 每步都改变类型。
- 解决：像第 22 章那样把第一个 layer 作为泛型 `F: Layer<Registry>` 传入，后续 `Option<OpenTelemetryLayer<...>>` 直接 `.with(...)` 到同一个链上；`EnvFilter` 最后加，才能同时过滤 fmt 与 OTel 两层。

**Q22：OpenTelemetry 测试超时，span 永远不导出。**

- 原因：`TraceLayer` 的 span 在响应 body 被完全消费后才关闭；测试拿到 `Response` 就调用 `shutdown`，body 未读取则 span 未结束。
- 解决：测试里先 `axum::body::to_bytes(response.into_body(), usize::MAX).await` 读完 body，再 `guard.shutdown().await`。另外 OTLP endpoint 只需写 base（如 `http://localhost:4318`），SDK 自动追加 `/v1/traces`；`TelemetryGuard::shutdown` 用 `spawn_blocking` 调用 `provider.shutdown()` 避免在异步运行时里阻塞。

**Q23：criterion 基准或 `cargo bench` 卡死。**

- 原因：criterion 0.8 会调用 `cargo metadata`，在已持有 cargo 目录锁或设置了奇怪的 `CARGO_TARGET_DIR` 时可能死锁；残留孤儿进程也会占用。
- 解决：运行前设置 `CARGO_TARGET_DIR` 与 `CRITERION_HOME`（`just bench` 已设置），清理残留 `hot_paths` 进程；不要同时在另一个终端执行 `cargo build/test`。

**Q24：`cargo clippy -- -D warnings` 在 `i64::div_ceil` 上报错。**

- 原因：`div_ceil` 在某些 Rust 版本尚未稳定或触发 `int_roundings` lint。改用 `(a + b - 1) / b` 或 `num_days()` + 余数判断（第 24 章 `compute_fine` 修复：用 `TimeDelta::num_days()` 加正余数判断向上取整，避免亚秒级误差）。

**Q25：`thiserror` 与 `anyhow` 怎么选？**

- 库里对外可匹配的错误用 `thiserror` 定义枚举（如 `AppError`）；只关心上下文与日志的内部错误用 `anyhow::Error`；`AppError::Internal(#[from] anyhow::Error)` 把内部错误包装为 500 且不泄露细节。

**Q26：`let ... && ...`（let chains）为什么能编译？**

- 需要 Rust 1.88+（workspace MSRV 1.88）。若用旧 toolchain 会报语法错误，请 `rustup update stable`。

**Q27：utoipa 6 的 `params(PageQuery)` / `IntoParams` 不生效或编译失败。**

- 确认 workspace MSRV ≥ 1.88，DTO 派生 `IntoParams` 并标注 `#[into_params(parameter_in = Query)]`；OpenAPI 里未注册的 schema 不会出现在 components 中，新增 DTO 记得加进 `ApiDoc::components(schemas(...))` 并更新 `tests/openapi.rs` 的路径/操作计数断言。

**Q28：CORS 预检失败 / 前端拿不到 `X-Request-Id` 或限流头。**

- 后端只允许 `[cors] allowed_origins` 白名单里的 `scheme://host[:port]`（精确匹配，含端口），并显式列出允许的方法与请求头；自定义响应头需要加入 `expose_headers`（第 26 章已暴露 `X-Request-Id`、`X-RateLimit-*`、`Retry-After`、`Idempotent-Replayed`）。

**Q29：JSON 日志与 Pretty 日志切换。**

- `LOG_FORMAT=json` 输出单行 JSON（包含 `method`/`path`/`trace_id` 字段）；默认 pretty 便于本地阅读。OTLP 导出由 `OTEL_EXPORTER_OTLP_ENDPOINT` 存在与否决定，二者可独立开关。

**Q30：限流中间件把 404/405 也计数了吗？**

- `/api/v1` 的限流挂在 `route_layer` 上，只对匹配到的路由生效；未匹配路径返回 404 不经过限流。HTTP 指标中间件同样挂在 `route_layer` 上，使用 `MatchedPath` 路由模板作为标签（如 `/api/v1/books/{id}`），避免把具体 UUID 当标签造成高基数。

## E.5 容器、部署与 CI

**Q31：`docker build` 很慢或找不到 `Cargo.toml`。**

- 原因：Dockerfile 位于 `code/Dockerfile`，构建上下文应为 `code/`：`docker build -f code/Dockerfile -t bookhub ./code`（Compose 中 `context: ..` + `dockerfile: Dockerfile`）。`.dockerignore` 排除了 `target/`、`.git`、`uploads/` 等。
- 缓存技巧：先复制 `Cargo.toml`/`Cargo.lock` 和 workspace 成员的 `Cargo.toml`，用空 `main.rs` 构建依赖层，再复制源码；也可用 `cargo-chef`。

**Q32：容器里应用启动失败但本地正常。**

- 检查：容器内配置被 `BOOKHUB_ENV=prod` 与 `BOOKHUB__DATABASE__URL=postgres://...@postgres:5432/...` 覆盖，主机名是服务名 `postgres`/`redis` 而不是 `localhost`；`prod.toml` 中监听 `0.0.0.0:3000`；数据库健康检查通过后 `depends_on: condition: service_healthy` 才启动应用。Compose 日志：`docker compose logs app`。

**Q33：K8s 中容器以只读根文件系统运行，上传封面报错。**

- 解决：Deployment 为 `/app/uploads` 挂载 `emptyDir`（或 PVC 对象存储）；同时 `securityContext` 使用非 root uid 10001、`readOnlyRootFilesystem: true`、`allowPrivilegeEscalation: false`。生产多副本时上传目录必须改为对象存储（见第 27、29 章）。

**Q34：CI 中 `cargo test` 连不上数据库或 Redis。**

- 检查 workflow 的 `services`：`postgres:17-alpine` 健康检查、`redis:8-alpine`；job 环境变量 `DATABASE_URL=postgres://bookhub:bookhub@localhost:5432/bookhub`；步骤里 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace --locked` 与本地 `just ci` 对齐一致。

**Q35：生产环境 HTTPS 下缺少 HSTS 或 Swagger UI 被 CSP 拦截。**

- HSTS 只在 `BOOKHUB_ENV=prod` 时附加；Swagger UI 路径 `/swagger-ui` 与 `/api-docs` 使用放宽的 CSP（允许内联脚本与样式），其它 API 使用 `default-src 'none'` 严格 CSP。若通过 Nginx/Ingress 终止 TLS，确保转发 `X-Forwarded-For` 与 `X-Forwarded-Proto`，并把上传大小限制与后端 2MB 对齐（Ingress 注解 `proxy-body-size: 2m`）。

**Q36：本地测试数据被改坏，想快速恢复。**

- 开发库：`docker compose down -v postgres redis` 后重启（**会清空数据**），应用启动自动重跑迁移；或手动 `TRUNCATE ... CASCADE` 后重新造数。上传目录 `code/bookhub/uploads/` 可清空。

**Q37：端口冲突（5432/6379/3000/16686/9090/3001）。**

- 修改 Compose 的宿主机端口映射（左边端口），同步修改 `BOOKHUB__DATABASE__URL` / `BOOKHUB__REDIS__URL` / `BOOKHUB__APP__PORT`；Prometheus 抓取目标在 `deploy/prometheus.yml`，Grafana 数据源在 `deploy/grafana/provisioning/datasources/datasources.yml`。

**Q38：`cargo fmt --all -- --check` 在 CI 失败但本地没改格式。**

- 运行 `cargo fmt --all`（`just fmt-fix`）后提交；CI 与本地使用同一 `rust-toolchain.toml` stable。注意第 28 章首次全仓格式化涉及 79 个文件，之后的提交应保持 fmt 干净。

## E.6 安全与测试习惯

**Q39：如何避免登录接口被计时攻击枚举用户名？**

- 第 26 章做法：未知用户时也执行一次 Argon2 校验（进程内缓存一份 dummy 哈希，`OnceLock`），使响应耗时接近密码错误路径；不管用户不存在还是密码错都返回 `INVALID_CREDENTIALS`。Argon2 是 CPU/内存密集型，务必在 `spawn_blocking` 中执行，避免阻塞 Tokio 工作线程。

**Q40：为什么 `.env` 与 `prod.toml` 不写 JWT 密钥？**

- 密钥属于环境秘密，应通过环境变量/Secret 注入：本地 `.env`（不入库），K8s `secretKeyRef`，CI 通过 secrets。代码仓库只保留开发默认值，并在生产校验中拒绝它。

**Q41：怎样给新增接口补测试？**

- 集成测试通常放在 `code/bookhub/tests/<feature>.rs`，用 `#[sqlx::test]` 拿到隔离数据库，构造 `AppState` + `router(state)`，通过 `tower::ServiceExt::oneshot` 发请求并断言状态码与 JSON；同时更新 `tests/openapi.rs` 中的路径数/操作数计数（当前 28 路径 / 42 操作）与 `ApiDoc` 注册。
