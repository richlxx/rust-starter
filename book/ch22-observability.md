# 第 22 章 可观测性：结构化日志、指标与链路追踪

到此为止，BookHub 已经具备完整的业务能力、缓存、限流、审计、幂等与 OpenAPI 文档。但把它放到生产环境后，新的问题会立刻出现：

- 凌晨两点告警响了，某接口 P99 延迟从 80ms 涨到 3s，怎么在几秒内确认是数据库慢查询、Redis 抖动，还是某个代码路径退化？
- 用户反馈「借阅按钮点了没反应」，日志里如何用请求 ID / trace_id 串起网关、BookHub、数据库的完整调用链？
- 哪本书最热门、每秒多少借阅、5xx 比例多少，如何画出可告警的面板？

回答这些问题的能力统称为**可观测性（Observability）**。它由三大支柱构成：

| 支柱 | 回答的问题 | 本书方案 |
|---|---|---|
| 日志（Logs） | 「这一刻发生了什么？」 | `tracing` + JSON 行日志，带 `trace_id` |
| 指标（Metrics） | 「系统整体健康状况如何？」 | `prometheus` crate + `GET /metrics` |
| 链路（Traces） | 「一次请求慢在哪一段？」 | OpenTelemetry + OTLP/HTTP → Jaeger |

本章在 BookHub 中同时落地三者，并补齐可观测性基础设施：Prometheus、Grafana、Jaeger 加入 `docker-compose.yml`。学完本章，你可以用一条 `curl` 抓到全部 Prometheus 指标，在 Jaeger UI 里看到一次借书请求的完整 span，并在 JSON 日志中按 `trace_id` 检索同一条链路的所有日志。

## 本章目标

- 用 `tracing-subscriber` 的 `json` 特性切换结构化日志，并在日志中注入 `trace_id`
- 用 `prometheus` crate 暴露 `/metrics`，理解**为什么 HTTP 指标的 path 标签必须用路由模板**
- 掌握中间件顺序：指标中间件放在最外层，才能统计到限流 429 与幂等重放
- 接入 OpenTelemetry：W3C `traceparent` 上下文提取、OTLP/HTTP 导出、优雅关闭时冲刷 span
- 为业务关键路径（借阅 / 归还）埋点业务计数器
- 完善健康检查体系：liveness 与 readiness 的职责划分
- 用 Docker Compose 启动 Prometheus + Grafana + Jaeger 本地可观测栈

## 本章对应代码

| 文件 | 变更 |
|---|---|
| `bookhub/src/telemetry.rs` | JSON 日志开关、OTel Layer 与 OTLP 导出、`traceparent` 解析、`trace_id` 记录、`TelemetryGuard` |
| `bookhub/src/metrics.rs` | 进程级指标注册表、HTTP 指标中间件、业务计数器、`/metrics` 处理函数 |
| `bookhub/src/routes.rs` | 挂载 `/metrics`、指标中间件、自定义 `TraceLayer` span、健康检查也记录指标 |
| `bookhub/src/modules/loans/service.rs` | 借阅 / 归还成功后递增业务计数器 |
| `bookhub/src/main.rs` | 持有 `TelemetryGuard`，优雅退出时关闭 Provider 冲刷 span |
| `bookhub/src/lib.rs` | 导出 `metrics` 模块 |
| `bookhub/docker-compose.yml` | 新增 `jaeger`、`prometheus`、`grafana` 服务 |
| `bookhub/deploy/prometheus.yml` | Prometheus 抓取配置 |
| `bookhub/deploy/grafana/provisioning/datasources/datasources.yml` | Grafana 自动配置 Prometheus / Jaeger 数据源 |
| `bookhub/tests/metrics.rs` | `/metrics` 指标与路由模板标签测试、业务计数器测试 |
| `bookhub/tests/otel.rs` | 假 OTLP collector 验证 span 导出与 `traceparent` 传播 |
| `code/Cargo.toml`、`bookhub/Cargo.toml` | 新增 `prometheus`、`tracing-subscriber` 的 `json` 特性、`tracing-opentelemetry`、`opentelemetry*` |

## 22.1 结构化日志：从文本到 JSON

### 22.1.1 为什么需要 JSON 日志

第 11 章我们用 `tracing_subscriber::fmt()` 输出人类可读日志，本地开发很舒服：

```text
2026-12-31T11:52:11.918Z  INFO bookhub: BookHub 已启动：http://127.0.0.1:3000/health/live
```

但生产环境的日志通常被采集到 Loki / ELK / ClickHouse，需要**按字段检索与聚合**。文本日志只能全文搜索，而 JSON 行日志每个字段都是结构化键值：

```json
{"timestamp":"2026-12-31T11:52:16.601824Z","level":"INFO","message":"finished processing request","latency":"0 ms","status":200,"target":"tower_http::trace::on_response","span":{"method":"GET","path":"/health/live","trace_id":"01a2cbf193d977c9bdf47a9e7ce8be1b","name":"http_request"}}
```

可以立刻写出「`level=ERROR` 且 `span.path="/api/v1/loans"` 且 `span.trace_id=xxx`」这类精确查询。

### 22.1.2 用 `LOG_FORMAT` 切换输出格式

`tracing-subscriber` 的 `json` 特性提供 `.json()` 格式化器。我们在工作区依赖中打开它：

```toml
tracing-subscriber = { version = "0.3", features = ["env-filter", "json", "registry"] }
```

然后在 `telemetry.rs` 中新增配置结构：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogFormat {
    #[default]
    Pretty,
    Json,
}

impl LogFormat {
    pub fn parse(value: &str) -> Self {
        if value.trim().eq_ignore_ascii_case("json") {
            Self::Json
        } else {
            Self::Pretty
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct TelemetryOptions {
    pub log_format: LogFormat,
    /// OTLP/HTTP 基础地址（如 http://localhost:4318）；None 时只记本地日志
    pub otlp_endpoint: Option<String>,
}
```

`TelemetryOptions::from_env()` 读取两个环境变量：

- `LOG_FORMAT=json`：输出 JSON 行日志（不区分大小写）；其余值或不设置为可读文本
- `OTEL_EXPORTER_OTLP_ENDPOINT`：设置后启用 OpenTelemetry 导出

本地运行：

```bash
LOG_FORMAT=json cargo run -p bookhub
```

### 22.1.3 请求 span 与 `trace_id`

JSON 日志的价值不止于格式，更在于**上下文关联**。我们给每个 HTTP 请求创建一个 `http_request` span，包含 `method`、`path` 和 `trace_id` 三个字段，日志事件会自动带上 span 信息：

```rust
fn make_request_span(request: &Request<axum::body::Body>) -> tracing::Span {
    let method = request.method();
    let path = request.uri().path();
    let span = tracing::info_span!(
        "http_request",
        method = %method,
        path = %path,
        trace_id = tracing::field::Empty,
    );
    telemetry::apply_trace_parent(&span, request.headers());
    telemetry::record_trace_id(&span, request.headers());
    span
}
```

并把它交给 `TraceLayer`：

```rust
TraceLayer::new_for_http()
    .make_span_with(make_request_span)
    .on_response(DefaultOnResponse::new().level(tracing::Level::INFO))
```

这里有两个关键点：

1. `on_response` 默认是 DEBUG 级别，改成 INFO 后每个请求都会输出一条访问日志，包含 `latency` 与 `status` 字段；
2. `trace_id` 字段先以 `tracing::field::Empty` 声明，随后由 `record_trace_id` 填充（下一节解释来源）。

> 注意：`tower-http` 的 `TraceLayer` 会等**响应体流结束**才关闭请求 span（日志里能看到 `on_eos: end of stream`）。这也解释了为什么在测试里必须把响应体读完，否则 span 一直未结束、不会导出——第 22.3 节的 OTel 测试就踩到了这一点。

### 22.1.4 日志中不要记录敏感信息

结构化日志很容易「顺手」把整个请求体打出来，但 BookHub 的注册 / 登录 / 刷新令牌请求包含明文密码与 refresh token。我们的原则：

- 只记录 `method`、`path`、`status`、`latency`、`trace_id` 等元数据；
- `AppError::Internal` 对外隐藏细节，内部日志记录错误链但不记录请求体；
- 审计日志（第 19 章）同样只存摘要 JSON，不存请求体；
- 生产环境可考虑在日志采集端增加脱敏规则，作为纵深防御。

## 22.2 Prometheus 指标

### 22.2.1 指标选型与核心概念

日志是「离散事件」，指标是「预聚合的时间序列」。Prometheus 拉取模型（pull）要求应用暴露一个 HTTP 端点（通常是 `GET /metrics`），返回文本格式的指标，例如：

```text
# HELP bookhub_http_requests_total HTTP 请求总数（按方法、路由模板、状态码）
# TYPE bookhub_http_requests_total counter
bookhub_http_requests_total{method="GET",path="/api/v1/books/{id}",status="404"} 1
# HELP bookhub_loans_created_total 成功创建的借阅记录总数
# TYPE bookhub_loans_created_total counter
bookhub_loans_created_total 0
```

四类指标：

| 类型 | 语义 | BookHub 中的例子 |
|---|---|---|
| Counter | 只增不减 | `bookhub_http_requests_total`、`bookhub_loans_created_total` |
| Gauge | 可增可减的瞬时值 | （第 23 章的每日统计任务可扩展） |
| Histogram | 分桶统计，可算分位数 | `bookhub_http_request_duration_seconds` |
| Summary | 客户端分位数（通常优先用 Histogram） | 本书不使用 |

### 22.2.2 进程级注册表

`prometheus` crate 的 `Registry` 是线程安全的指标容器。我们用 `OnceLock` 在进程内只初始化一次：

```rust
pub struct Metrics {
    registry: Registry,
    http_requests_total: IntCounterVec,
    http_request_duration_seconds: HistogramVec,
    loans_created_total: IntCounter,
    loans_returned_total: IntCounter,
}

static METRICS: OnceLock<Metrics> = OnceLock::new();

pub fn metrics() -> &'static Metrics {
    METRICS.get_or_init(Metrics::new)
}
```

构造时逐个 `Registry::register`。直方图分桶要贴合接口延迟分布，BookHub 使用：

```rust
vec![0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0]
```

覆盖 5ms ~ 10s 的范围（注意 `axum` 全局超时是 10s，桶上限与它对齐）。

### 22.2.3 高基数陷阱：path 标签必须用路由模板

这是本章**最重要的工程经验**。如果在中间件里把原始 `request.uri().path()` 作为标签：

```text
bookhub_http_requests_total{path="/api/v1/books/0193a1b2-7c3d-..."} 1
bookhub_http_requests_total{path="/api/v1/books/0193a1b2-9f01-..."} 1
```

每本书、每个用户的 UUID 不同，标签组合就会无限膨胀——Prometheus 中称为**高基数（high cardinality）**，轻则内存暴涨，重则抓取超时。正确做法是使用 axum 的路由模板 `/api/v1/books/{id}`。

axum 的路由匹配阶段会把 `MatchedPath` 放进请求扩展（extension）。只要中间件通过 `route_layer` 挂载（在路由匹配之后执行），就能拿到它：

```rust
pub async fn middleware(request: Request<Body>, next: Next) -> Response<Body> {
    let start = Instant::now();
    let method = request.method().as_str().to_owned();
    let path = request
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| matched.as_str().to_owned())
        .unwrap_or_else(|| "unmatched".to_owned());

    let response = next.run(request).await;

    metrics().observe_http(&method, &path, response.status().as_u16(), start.elapsed());
    response
}
```

这正是我们在 `routes.rs` 中把指标中间件挂到 `api_v1` 的 `route_layer` 上的原因：

```rust
let api_v1 = auth_routes
    .merge(business_routes)
    .route_layer(middleware::from_fn_with_state(state.clone(), audit_middleware))
    .route_layer(middleware::from_fn_with_state(state.clone(), idempotency_middleware))
    // 指标中间件位于最外层：限流 429、幂等重放等所有 /api/v1 请求都会被计数
    .route_layer(middleware::from_fn(metrics::middleware));
```

理清这里的**洋葱顺序**（后添加的层更靠外，先接触请求）：

```text
请求 → metrics（记录全部）→ idempotency（重放短路）→ audit → rate_limit → handler → ... → 响应
```

- metrics 放在最外层，所以被限流返回 429 的请求、幂等重放直接返回的请求都会被计入 QPS 与状态码分布；
- audit 只记录「未被限流、未被重放短路且业务成功」的写请求（第 19 章），二者职责不冲突；
- 如果反过来把 metrics 放最内层，你会漏掉最需要告警的 429 与 5xx 早期拒绝。

健康检查路由 `health_routes` 也单独挂了 `metrics::middleware`，因此 `/health/live`、`/health/ready` 的探针请求同样可观测。`swagger-ui` 与 `/metrics` 本身不挂指标中间件，避免监控抓取污染业务 QPS（也避免 `/metrics` 被 `/api/v1` 的限流与审计影响）：

```rust
Router::new()
    .merge(health_routes)
    .route("/metrics", get(metrics::handler))
    .nest("/api/v1", api_v1)
    ...
```

### 22.2.4 业务计数器与 `/metrics` 处理函数

除了 HTTP 通用指标，业务指标更能反映产品健康度。我们在借阅成功提交事务后、归还成功后递增计数器：

```rust
// src/modules/loans/service.rs
tx.commit().await?;
cache::invalidate_book(&state.redis, payload.book_id).await;
crate::metrics::inc_loans_created();
```

```rust
tx.commit().await?;
cache::invalidate_book(&state.redis, loan.book_id).await;
crate::metrics::inc_loans_returned();
```

注意计数器在**事务提交成功之后**递增：如果事务回滚或发生冲突返回 409，不应该计入「成功借阅」。这也说明业务埋点应该放在 service 层的结果边界，而不是 handler 或 SQL 层。

`/metrics` 处理函数用 `TextEncoder` 渲染所有指标：

```rust
pub async fn handler() -> impl axum::response::IntoResponse {
    ([(header::CONTENT_TYPE, METRICS_CONTENT_TYPE)], metrics().render())
}
```

`METRICS_CONTENT_TYPE` 是 `text/plain; version=0.0.4; charset=utf-8`，这是 Prometheus 文本格式的标准 Content-Type。

### 22.2.5 常用 PromQL

拿到指标后，可以在 Prometheus / Grafana 中这样查询：

```promql
# 每秒请求数（按路由）
sum by (path) (rate(bookhub_http_requests_total[1m]))

# 5xx 错误比例
sum(rate(bookhub_http_requests_total{status=~"5.."}[5m]))
/
sum(rate(bookhub_http_requests_total[5m]))

# P95 延迟（Histogram 分位数）
histogram_quantile(
  0.95,
  sum by (le, path) (rate(bookhub_http_request_duration_seconds_bucket[5m]))
)

# 每分钟成功借阅量
increase(bookhub_loans_created_total[1m])

# 429 限流次数（按路由）
sum by (path) (increase(bookhub_http_requests_total{status="429"}[5m]))
```

> Histogram 的 `le` 标签必须保留在 `sum by` 中，否则 `histogram_quantile` 无法计算分位数；`+Inf` 桶用于计算总请求数。

### 22.2.6 测试：验证 `/metrics` 与路由模板

`tests/metrics.rs` 包含两个测试：

1. `metrics_endpoint_reports_http_metrics_with_route_template`
   - 请求一次不存在的图书 `/api/v1/books/{随机UUID}`（返回 404），再请求 `/health/live`；
   - 抓取 `/metrics`，断言出现
     `bookhub_http_requests_total{method="GET",path="/api/v1/books/{id}",status="404"}`；
   - 断言输出中**不包含原始 UUID**——直接验证了没有高基数问题。
2. `borrow_and_return_update_business_metrics`
   - 通过 API 完成管理员建档 → 图书 → 副本 → 会员借阅 → 归还；
   - 在 `/metrics` 输出中读取 `bookhub_loans_created_total` 与 `bookhub_loans_returned_total`，断言各自精确 +1。

获取指标值的小工具按行解析文本格式：

```rust
fn metric_value(metrics: &str, name: &str) -> u64 {
    metrics
        .lines()
        .find_map(|line| {
            let mut parts = line.split_whitespace();
            if parts.next() == Some(name)
                && let Some(value) = parts.next()
            {
                return value.parse().ok();
            }
            None
        })
        .unwrap_or(0)
}
```

## 22.3 OpenTelemetry 链路追踪

### 22.3.1 为什么需要分布式追踪

有了日志和指标，为什么还需要 Trace？考虑一次借书请求 `POST /api/v1/loans`：

1. 认证中间件解析 JWT；
2. 限流中间件调用 Redis Lua 脚本；
3. 幂等中间件读 Redis 并缓冲请求体；
4. 业务层开启 PostgreSQL 事务，依次获取用户咨询锁、图书咨询锁、选择副本、写借阅、更新预约；
5. 提交事务后失效 Redis 缓存；
6. 审计中间件再写一条审计日志。

指标只能告诉你「借书接口 P95 变慢了」，日志需要按时间戳人工拼接，而 Trace 把这一串操作组织成一棵带时间轴的 **Span 树**，一眼看出耗时集中在哪一步、以及跨服务时请求经过了哪些系统。

OpenTelemetry（OTel）是 CNCF 的厂商中立标准，核心概念：

- **Trace**：一条完整调用链，由全局唯一的 128 位 `trace_id` 标识；
- **Span**：调用链中的一个操作，有 64 位 `span_id`、父 span、起止时间、属性与事件；根 span 的 trace 即整条链路；
- **Context Propagation**：跨进程传递上下文的标准是 W3C Trace Context，HTTP 头 `traceparent` 格式为
  `version-trace_id-parent_id-flags`，例如：
  `00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01`；
- **OTLP**：OpenTelemetry Protocol，将 span 发送到 Collector / Jaeger 等后端的协议，支持 gRPC（4317）与 HTTP（4318）。

### 22.3.2 依赖与版本

```toml
opentelemetry = { version = "0.33", default-features = false, features = ["trace"] }
opentelemetry_sdk = { version = "0.33", default-features = false, features = ["trace"] }
opentelemetry-otlp = { version = "0.33", default-features = false, features = ["trace", "http-proto", "reqwest-blocking-client"] }
tracing-opentelemetry = { version = "0.34", default-features = false }
```

几个选型考虑：

- **OTLP/HTTP + `reqwest-blocking-client`**：默认的 `BatchSpanProcessor` 使用独立后台线程导出 span。异步 HTTP 客户端（`reqwest-client` / `hyper-client`）需要 Tokio 运行时，在这个独立线程里不可用；`reqwest-blocking-client` 恰好与后台线程模型匹配，且不需要引入 tonic/gRPC 的庞大依赖树；
- `default-features = false` 裁掉了 metrics / logs 导出与内部日志，只导出 trace（指标我们已用 Prometheus）；
- 版本必须配对：`tracing-opentelemetry 0.34` 依赖 `opentelemetry 0.33`，OTLP 导出器也必须是 `0.33.x`。

### 22.3.3 构建 Provider 与 Layer

```rust
fn build_tracer_provider(endpoint: &str) -> Result<SdkTracerProvider, String> {
    let traces_endpoint = if endpoint.ends_with("/v1/traces") {
        endpoint.to_owned()
    } else {
        format!("{}/v1/traces", endpoint.trim_end_matches('/'))
    };
    let exporter = SpanExporter::builder()
        .with_http()
        .with_endpoint(traces_endpoint)
        .with_timeout(Duration::from_secs(3))
        .build()
        .map_err(|err| format!("构建 OTLP SpanExporter 失败：{err}"))?;

    let resource = Resource::builder().with_service_name("bookhub").build();
    Ok(SdkTracerProvider::builder()
        .with_resource(resource)
        .with_batch_exporter(exporter)
        .build())
}
```

- 环境变量 `OTEL_EXPORTER_OTLP_ENDPOINT` 约定是**基础地址**（如 `http://localhost:4318`），OTLP/HTTP 的 trace 路径是 `/v1/traces`，所以这里补全路径；如果用户直接写到 `/v1/traces` 也兼容；
- `Resource` 的 `service.name = "bookhub"` 会出现在 Jaeger 的服务下拉框里；
- `with_batch_exporter` 批量异步导出，避免每个 span 同步阻塞业务线程；超时 3 秒防止后端不可用时拖垮应用。

把 tracing 订阅者组装起来：

```rust
fn init_subscriber<F>(fmt_layer: F, provider: Option<SdkTracerProvider>, filter: EnvFilter)
where
    F: Layer<Registry> + Send + Sync + 'static,
{
    let otel_layer = provider.map(|provider| {
        let tracer = provider.tracer("bookhub");
        OpenTelemetryLayer::new(tracer)
    });
    tracing_subscriber::registry()
        .with(fmt_layer)
        .with(otel_layer)
        .with(filter)
        .init();
}
```

这段代码里有三个值得注意的 Rust / tracing 细节：

1. **泛型而不是 `Box<dyn Layer<_>>`**：JSON 与 Pretty 两种 `fmt::Layer` 类型不同，`Box<dyn Layer<Registry>>` 只对 `Registry` 这一种 Subscriber 实现了 `Layer`，无法叠加到 `Layered<...>` 上。用泛型函数 `F: Layer<Registry>`，让每种格式的具体类型各自走一遍组装逻辑，零成本抽象。
2. **`EnvFilter` 放在最后**：在 `tracing-subscriber` 中作为 Layer 使用的 `EnvFilter` 会过滤它之前添加的所有 Layer（官方推荐写法 `registry().with(fmt).with(EnvFilter)`）。放在最后，日志与 OTel 两个层都受 `RUST_LOG` 控制。
3. **`Option<OpenTelemetryLayer<...>>`**：未配置 OTLP 地址时是 `None`，`Option<L>` 实现了 `Layer`，相当于空操作，不导出任何 span，本地开发零额外开销。

### 22.3.4 W3C `traceparent` 解析与上下文传播

微服务架构中，调用方（网关或其他服务）会传入 `traceparent`，BookHub 必须把它作为父上下文，才能拼出跨服务完整链路。我们没有引入额外的 propagator 依赖，而是直接解析 W3C 标准头：

```rust
pub fn parse_trace_parent(raw: &str) -> Option<Context> {
    let mut parts = raw.trim().split('-');
    let version = parts.next()?;
    let trace_id = parts.next()?;
    let parent_id = parts.next()?;
    let flags = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    // 校验长度与十六进制字符，拒绝全零的非法 TraceId / SpanId
    ...
    let span_context = SpanContext::new(
        TraceId::from_hex(trace_id).ok()?,
        SpanId::from_hex(parent_id).ok()?,
        TraceFlags::new(u8::from_str_radix(flags, 16).ok()?),
        true, // remote parent
        TraceState::default(),
    );
    Some(Context::new().with_remote_span_context(span_context))
}
```

请求进入 `make_request_span` 时：

```rust
telemetry::apply_trace_parent(&span, request.headers()); // 设置父上下文
telemetry::record_trace_id(&span, request.headers());    // 取 trace_id 写入 span 字段
```

`record_trace_id` 的优先级设计：

1. 若启用了 OTel Layer，`span.context().span().span_context().trace_id()` 是权威值（新根 span 会自动生成随机 trace_id，带 `traceparent` 时继承父 trace_id）；
2. 未启用 OTel 时，退化为入站 `traceparent` 中的 trace_id；
3. 都没有时，用 `Uuid::now_v7()` 的简单格式生成 32 位十六进制本地 ID。

这样无论是否开启 OTLP 导出，JSON 日志里始终有 `trace_id` 字段可以聚合检索，并且开启导出后与 Jaeger 中的 trace_id 完全一致。

> 生产系统通常还需要**出站传播**：BookHub 调用其他服务时，用 `TraceContextPropagator::inject` 把当前上下文写进 `traceparent` 请求头。BookHub 目前没有下游 HTTP 调用，因此未实现；接入支付、通知等服务时按同样方式补上即可。

### 22.3.5 优雅关闭：`TelemetryGuard`

`BatchSpanProcessor` 在内存中缓冲尚未导出的 span（默认每 5 秒或每 512 条导出一批）。如果进程直接退出，最后一批 span 就丢了。因此 `init_telemetry_with` 返回一个 `TelemetryGuard`：

```rust
pub struct TelemetryGuard {
    tracer_provider: Option<SdkTracerProvider>,
}

impl TelemetryGuard {
    pub async fn shutdown(mut self) {
        let Some(provider) = self.tracer_provider.take() else {
            return;
        };
        // Provider 内部持有阻塞式 HTTP 客户端，放到阻塞线程池关闭，
        // 避免在异步上下文里析构 reqwest 的内部 runtime 造成 panic
        let _ = tokio::task::spawn_blocking(move || {
            let _ = provider.shutdown();
        })
        .await;
    }
}
```

`main.rs` 中必须在 `axum::serve` 结束（收到 SIGTERM / Ctrl+C 且所有请求处理完毕）后调用：

```rust
let telemetry_guard = telemetry::init_telemetry();
...
axum::serve(listener, build_router(state))
    .with_graceful_shutdown(shutdown_signal())
    .await
    .expect("服务器异常退出");
tracing::info!("BookHub 已优雅退出");
telemetry_guard.shutdown().await;
```

顺序很重要：先停止接收新请求并等待在途请求结束，关闭 tracing span，最后冲刷 OTLP 导出。

### 22.3.6 测试：用假 Collector 验证导出

`tests/otel.rs` 启动一个极简的 TCP 假 OTLP collector：

1. 绑定 `127.0.0.1:0` 拿随机端口，异步接收连接；
2. 读取 HTTP 请求行、头与 `Content-Length` 指定的请求体，通过 channel 把 `(请求行, body)` 发给测试；
3. 返回 `200 OK`；
4. 测试用 `init_telemetry_with` 把 `otlp_endpoint` 指向这个假 collector；
5. 向 BookHub 路由发一个 `GET /health/live`，携带 `traceparent: 00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01`；
6. **读完响应体**（让 `TraceLayer` 关闭 span），调用 `guard.shutdown().await` 冲刷；
7. 从 collector 拿到请求，断言：
   - 请求行是 `POST /v1/traces`；
   - body 非空，且包含 16 字节的 `4bf92f...4736` trace_id（OTLP protobuf 中 trace_id 字段的原始字节）。

这个测试同时验证了「OTLP 导出链路可用」「入站 traceparent 被正确继承」「关闭 Guard 会冲刷缓存中的 span」，而且不依赖 Jaeger 容器。

## 22.4 健康检查体系与可观测性

第 12 章已经实现两个探针，本章进一步明确它们在 Kubernetes / 负载均衡下的职责，并把探针请求纳入指标：

| 探针 | 路径 | 检查内容 | 用途 |
|---|---|---|---|
| Liveness | `GET /health/live` | 仅进程存活，不访问任何依赖 | 失败则**重启容器**；绝不能依赖数据库，否则数据库抖动会导致 Pod 雪崩重启 |
| Readiness | `GET /health/ready` | PostgreSQL ping + Redis ping（各自 2s 超时） | 失败则**摘除流量**（从 Service Endpoints 移除），恢复后自动加回 |

`/health/ready` 的实现要点：

```rust
let db_ok = tokio::time::timeout(Duration::from_secs(2), db::ping(&state.db))
    .await
    .is_ok_and(|result| result.is_ok());
let redis_ok = tokio::time::timeout(Duration::from_secs(2), cache::ping(&state.redis))
    .await
    .is_ok_and(|result| result.is_ok());
```

- 每个检查独立超时，防止 TCP 半开连接让探针本身挂死；
- 返回体中分别标注 `database` 与 `redis` 状态，排障时一眼看出哪个依赖挂了；
- 负载均衡与 K8s 配置建议：liveness `periodSeconds: 10, failureThreshold: 3`，readiness `periodSeconds: 5, failureThreshold: 2`，startupProbe 覆盖启动迁移时间。

另外，第 12 章的 `/health/ready` 在数据库或 Redis 故障时返回 503，同时 `tower-http` 的 `TimeoutLayer` 与 `CompressionLayer` 等全局层对健康检查同样生效。监控侧可以用 `bookhub_http_requests_total{path="/health/ready",status="503"}` 直接告警依赖故障。

## 22.5 本地可观测栈：Prometheus + Grafana + Jaeger

`docker-compose.yml` 新增三个服务：

```yaml
  jaeger:
    image: jaegertracing/all-in-one:1.62.0
    environment:
      COLLECTOR_OTLP_ENABLED: "true"
    ports:
      - "16686:16686" # Jaeger UI
      - "4318:4318"   # OTLP/HTTP

  prometheus:
    image: prom/prometheus:v3.1.0
    volumes:
      - ./deploy/prometheus.yml:/etc/prometheus/prometheus.yml:ro
    ports:
      - "9090:9090"
    extra_hosts:
      - "host.docker.internal:host-gateway"

  grafana:
    image: grafana/grafana:11.4.0
    environment:
      GF_SECURITY_ADMIN_USER: admin
      GF_SECURITY_ADMIN_PASSWORD: admin
    volumes:
      - ./deploy/grafana/provisioning:/etc/grafana/provisioning:ro
    ports:
      - "3001:3000"
    depends_on:
      - prometheus
      - jaeger
```

端口规划（避免冲突）：

| 组件 | 宿主机端口 | 说明 |
|---|---|---|
| BookHub | 3000 | 应用 |
| PostgreSQL | 5432 | 数据库 |
| Redis | 6379 | 缓存 |
| Jaeger UI | 16686 | 链路检索 |
| OTLP/HTTP | 4318 | BookHub 上报 span |
| Prometheus | 9090 | 指标查询与抓取 |
| Grafana | 3001 | 仪表盘（容器内 3000 被 BookHub 占用/习惯对齐） |

`deploy/prometheus.yml`：

```yaml
global:
  scrape_interval: 15s
  evaluation_interval: 15s

scrape_configs:
  - job_name: bookhub
    metrics_path: /metrics
    static_configs:
      # 本机直接 cargo run 时，Prometheus 容器通过 host.docker.internal 访问宿主机 3000 端口；
      # 第 27 章把 BookHub 也容器化后，这里改为 app:3000。
      - targets: ["host.docker.internal:3000"]
```

Linux 上容器里的 `host.docker.internal` 需要 `extra_hosts: host.docker.internal:host-gateway` 才能解析到宿主机，compose 中已配置。

Grafana 通过 provisioning 自动加好两个数据源（`deploy/grafana/provisioning/datasources/datasources.yml`）：

```yaml
apiVersion: 1

datasources:
  - name: Prometheus
    type: prometheus
    access: proxy
    url: http://prometheus:9090
    isDefault: true

  - name: Jaeger
    type: jaeger
    access: proxy
    url: http://jaeger:16686
```

### 22.5.1 启动与验证

```bash
# 1. 启动全部基础设施
cd code/bookhub
docker compose up -d

# 2. 启动 BookHub：开启 JSON 日志并导出链路到 Jaeger
LOG_FORMAT=json \
OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:4318 \
cargo run -p bookhub

# 3. 触发一些请求
curl -s http://localhost:3000/health/live
curl -s http://localhost:3000/api/v1/books/hot
curl -s http://localhost:3000/metrics | head -20

# 4. 查看 Jaeger 中的链路（服务名选 bookhub）
open http://localhost:16686

# 5. 查看 Prometheus 是否抓取成功
open http://localhost:9090/targets

# 6. 打开 Grafana（admin/admin），用 Prometheus 数据源查询 BookHub 指标
open http://localhost:3001
```

也可以把环境变量写进 `.env`（模板已补充）：

```bash
LOG_FORMAT=json
OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:4318
```

> 若只想用基础组件，可执行 `docker compose up -d postgres redis`；Jaeger / Prometheus / Grafana 只在需要观测时启动。生产环境应把 `/metrics` 限制在内网或监控网段，不要把 9090/16686/3001 直接暴露公网。

## 22.6 告警与仪表盘：四个黄金信号

Google SRE 提出的四个黄金信号（Golden Signals）非常适合映射到本章指标：

| 信号 | 指标 | 示例告警 |
|---|---|---|
| 流量 Traffic | `sum(rate(bookhub_http_requests_total[1m]))` | 突增 / 突降（流量归零往往意味着上游故障） |
| 错误 Errors | 5xx 比例、429 比例 | `5xx 比例 > 1% 持续 5 分钟` |
| 延迟 Latency | `histogram_quantile(0.95, ...)` | `P95 > 1s 持续 5 分钟` |
| 饱和度 Saturation | 连接池使用率、CPU、内存 | 数据库连接池等待、Redis 内存 |

Prometheus 告警规则示例（`deploy/alerts.yml`，可在后续运维章节继续补充）：

```yaml
groups:
  - name: bookhub
    rules:
      - alert: BookHubHigh5xxRate
        expr: |
          sum(rate(bookhub_http_requests_total{status=~"5.."}[5m]))
          /
          sum(rate(bookhub_http_requests_total[5m])) > 0.01
        for: 5m
        labels:
          severity: critical
        annotations:
          summary: "BookHub 5xx 比例超过 1%"

      - alert: BookHubHighLatency
        expr: |
          histogram_quantile(
            0.95,
            sum by (le) (rate(bookhub_http_request_duration_seconds_bucket[5m]))
          ) > 1
        for: 5m
        labels:
          severity: warning
        annotations:
          summary: "BookHub P95 延迟超过 1s"

      - alert: BookHubReadinessFailing
        expr: |
          sum(rate(bookhub_http_requests_total{path="/health/ready",status="503"}[2m])) > 0
        for: 2m
        labels:
          severity: critical
        annotations:
          summary: "BookHub 就绪探针连续失败，数据库或 Redis 可能不可用"
```

Grafana 面板建议至少包含：QPS（按路由）、状态码分布、P50/P95/P99 延迟、借阅/归还速率、限流 429 次数、就绪探针状态。仪表盘 JSON 可按需在 UI 中创建后导出。

成本与运维提醒：

- 指标基数要克制：路由模板已经是低基数，但**不要再给指标加 user_id / book_id 标签**；
- 日志量大时在采集端（Promtail / Vector / OTel Collector）做采样、限流与保留策略；
- Trace 采样：本地/测试可全量，生产高流量下可在 OTel Collector 配置尾部采样（tail sampling），只保留慢请求与错误请求的完整链路；
- 所有可观测组件（Prometheus / Grafana / Jaeger）属于**生产基础设施**，不要把其端口暴露到公网，Grafana 默认密码必须修改。

## C++ 开发者对照

| 主题 | C++ 常见做法 | Rust / BookHub 做法 |
|---|---|---|
| 结构化日志 | spdlog JSON sink / fmt 自定义 | `tracing` 字段 + `tracing-subscriber` JSON formatter，span 上下文自动附加 |
| 日志过滤 | 运行时级别 / 不同 logger | `EnvFilter` 语法 `target=level`，可按模块动态过滤 |
| 指标 | prometheus-cpp `Family<Counter>` / `Exposer` | `prometheus` crate `Registry` + `IntCounterVec` + `HistogramVec`，`OnceLock` 全局注册表 |
| 分布式追踪 | OpenTelemetry C++ SDK，手动 `StartSpan` / RAII `Scope` | `tracing` span 自动映射为 OTel span，通过 Layer 组合而不是侵入业务代码 |
| 上下文传播 | 手写 `traceparent` 解析与注入 | 我们手写了 W3C 解析（约 40 行），也可用 `TraceContextPropagator` |
| 优雅关闭 | 手动 `provider->Shutdown()` | `TelemetryGuard::shutdown().await`，配合 `spawn_blocking` 避免阻塞运行时 |
| 采样与导出 | BatchSpanProcessor + exporter | `with_batch_exporter` 默认后台线程批量导出，`reqwest-blocking-client` |

心智转换：Rust 的 `tracing` 把「日志」和「span」统一成一套宏与订阅体系，OpenTelemetry 只是其中一个 Layer；你不需要像 C++ 那样在业务代码里到处传递 `Tracer` 指针，只要创建 span，订阅者负责把同一份 span 数据同时送往 stdout（日志）与 OTLP（链路）。

## 常见坑

1. **用原始 URI 当指标标签**
   `/api/v1/books/<uuid>` 每本书一个标签值，时间序列爆炸。必须用 `MatchedPath` 路由模板，并用测试断言输出中不包含原始 UUID。

2. **指标中间件放错位置**
   放在 `route_layer` 最内层会漏掉限流 429、超时与幂等重放；放在全局 `Router::layer`（路由匹配之前）则拿不到 `MatchedPath` 扩展。正确做法是挂在 `api_v1` 的 `route_layer` 最外层。

3. **`EnvFilter` 没有过滤到 OTel 层**
   把 `EnvFilter` 作为 Layer 添加到 `registry().with(fmt).with(otel).with(filter)` 的**最后**，否则它只影响后续层或完全不生效。

4. **`Box<dyn Layer<Registry>>` 无法与其他 Layer 组合**
   `impl Layer<S> for Box<dyn Layer<S>>` 的 `S` 被固定为 `Registry`，叠加后 Subscriber 变成 `Layered<...>`，类型不再匹配。用泛型函数或 `Option<Layer>` 保持具体类型。

5. **BatchSpanProcessor 与异步 HTTP 客户端不兼容**
   默认批处理器在独立 std 线程导出 span，异步 `reqwest-client` / `hyper-client` 需要 Tokio 运行时上下文，会导出失败。选择 `reqwest-blocking-client`（与批处理器线程匹配），或启用异步运行时处理器特性并显式使用对应的 `BatchSpanProcessor`。

6. **进程退出丢最后一批 span**
   不调用 `provider.shutdown()` 就退出，缓冲中的 span 全部丢失。用 `TelemetryGuard` 在优雅关闭流程末尾冲刷；并在异步代码中用 `spawn_blocking` 执行关闭，避免 reqwest 内部 runtime 在 Tokio 上下文析构时 panic。

7. **OTLP 端点多写或少写 `/v1/traces`**
   环境变量 `OTEL_EXPORTER_OTLP_ENDPOINT` 通常是基础地址 `http://localhost:4318`，但编程式 `with_endpoint` 会把它当作完整 URL 使用，不会自动补路径。BookHub 在代码里做了兼容补全。

8. **测试里不读响应体，span 不关闭**
   `tower-http` 的 `TraceLayer` 在响应体流结束（`on_eos`）时才关闭 span；`oneshot` 拿到 `Response` 后若不 `to_bytes().await` 消费 body，span 一直存活，OTLP 测试就会超时收不到数据。

9. **把 `/metrics` 放进 `/api/v1` 或暴露公网**
   `/metrics` 不应受业务限流与审计影响，也不应放在需要 JWT 的路径下；但生产环境必须限制访问来源（内网 / 监控网段），因为它会暴露路由结构与业务量。

10. **在日志里打印密码、Token 与请求体**
    注册/登录/刷新令牌是高频泄露点。日志只记录元数据，敏感字段一律不入日志；审计日志同样遵循最小化原则。

## 小结与练习

本章为 BookHub 装上了生产级的「眼睛」：

- `LOG_FORMAT=json` 输出结构化 JSON 日志，每个请求的 span 携带 `method`、`path`、`trace_id`；
- `GET /metrics` 暴露 HTTP 计数/延迟直方图与借阅业务计数器，path 标签使用路由模板避免高基数；
- 接入 OpenTelemetry，解析入站 W3C `traceparent`，通过 OTLP/HTTP 批量导出到 Jaeger，并在优雅关闭时冲刷；
- 健康检查与可观测性栈（Prometheus + Grafana + Jaeger）完成本地闭环，并给出黄金信号告警示例。

练习：

1. 为 `/health/ready` 的每个检查项增加耗时记录（如 `bookhub_health_check_duration_seconds{check="database"}` 直方图），思考如何复用 `metrics::Metrics` 而不让注册逻辑散落各处。
2. 增加一个 Gauge `bookhub_open_loans`，在应用启动时从数据库加载未归还借阅数，并在借阅/归还路径更新；讨论多实例部署下 Gauge 的局限性（每个实例只反映自己观察到的变化）。
3. 给 OTel 增加出站传播封装函数 `inject_trace_parent(headers: &mut HeaderMap)`，并用单元测试验证生成的 `traceparent` 能通过 `parse_trace_parent` 还原出同一个 trace_id（为后续调用外部服务做准备）。
4. 在 Grafana 中导入/创建一个 BookHub 仪表盘，包含 QPS、5xx 比例、P95 延迟、借阅速率与 429 次数五个面板，并尝试配置一条 5xx 告警规则。
5. 思考：如果把 `bookhub_http_requests_total` 的 `path` 标签改为原始 URI，在 1 万本书、每天 100 万请求的场景下会产生多少条时间序列？从内存与抓取耗时两个角度估算影响。

下一章进入**后台任务与定时作业**：用 PostgreSQL 咨询锁实现多实例安全的任务调度，完成逾期扫描、预约过期清理、每日统计聚合，以及 `GET /admin/stats/overview` 运营总览接口。
