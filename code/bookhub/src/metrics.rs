//! Prometheus 指标：HTTP 请求计数 / 延迟直方图与核心业务计数器。
//!
//! 指标注册在进程级全局 `Registry` 中，通过 `GET /metrics` 暴露为 Prometheus 文本格式。
//! HTTP 指标的 `path` 标签使用 axum 的路由模板（`MatchedPath`），而不是原始 URI，
//! 避免 `/books/<uuid>` 这类动态路径把时间序列基数撑爆。

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::MatchedPath;
use axum::http::{Request, Response, header};
use axum::middleware::Next;
use prometheus::{
    Encoder, HistogramOpts, HistogramVec, IntCounter, IntCounterVec, Opts, Registry, TextEncoder,
};

pub const METRICS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

pub struct Metrics {
    registry: Registry,
    http_requests_total: IntCounterVec,
    http_request_duration_seconds: HistogramVec,
    loans_created_total: IntCounter,
    loans_returned_total: IntCounter,
}

static METRICS: OnceLock<Metrics> = OnceLock::new();

/// 进程级指标单例（首次访问时注册所有指标）。
pub fn metrics() -> &'static Metrics {
    METRICS.get_or_init(Metrics::new)
}

impl Metrics {
    fn new() -> Self {
        let registry = Registry::new();

        let http_requests_total = IntCounterVec::new(
            Opts::new(
                "http_requests_total",
                "HTTP 请求总数（按方法、路由模板、状态码）",
            )
            .namespace("bookhub"),
            &["method", "path", "status"],
        )
        .expect("注册 http_requests_total 失败");

        let http_request_duration_seconds = HistogramVec::new(
            HistogramOpts::new("http_request_duration_seconds", "HTTP 请求处理耗时（秒）")
                .namespace("bookhub")
                .buckets(vec![
                    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
                ]),
            &["method", "path"],
        )
        .expect("注册 http_request_duration_seconds 失败");

        let loans_created_total = IntCounter::with_opts(
            Opts::new("loans_created_total", "成功创建的借阅记录总数").namespace("bookhub"),
        )
        .expect("注册 loans_created_total 失败");

        let loans_returned_total = IntCounter::with_opts(
            Opts::new("loans_returned_total", "成功归还的借阅记录总数").namespace("bookhub"),
        )
        .expect("注册 loans_returned_total 失败");

        registry
            .register(Box::new(http_requests_total.clone()))
            .expect("注册 http_requests_total 失败");
        registry
            .register(Box::new(http_request_duration_seconds.clone()))
            .expect("注册 http_request_duration_seconds 失败");
        registry
            .register(Box::new(loans_created_total.clone()))
            .expect("注册 loans_created_total 失败");
        registry
            .register(Box::new(loans_returned_total.clone()))
            .expect("注册 loans_returned_total 失败");

        Self {
            registry,
            http_requests_total,
            http_request_duration_seconds,
            loans_created_total,
            loans_returned_total,
        }
    }

    pub fn observe_http(&self, method: &str, path: &str, status: u16, duration: Duration) {
        self.http_requests_total
            .with_label_values(&[method, path, &status.to_string()])
            .inc();
        self.http_request_duration_seconds
            .with_label_values(&[method, path])
            .observe(duration.as_secs_f64());
    }

    pub fn inc_loans_created(&self) {
        self.loans_created_total.inc();
    }

    pub fn inc_loans_returned(&self) {
        self.loans_returned_total.inc();
    }

    /// 以 Prometheus 文本格式渲染当前所有指标。
    pub fn render(&self) -> String {
        let encoder = TextEncoder::new();
        let families = self.registry.gather();
        let mut buffer = Vec::new();
        encoder
            .encode(&families, &mut buffer)
            .expect("编码 Prometheus 指标失败");
        String::from_utf8(buffer).expect("Prometheus 文本输出不是合法 UTF-8")
    }
}

pub fn inc_loans_created() {
    metrics().inc_loans_created();
}

pub fn inc_loans_returned() {
    metrics().inc_loans_returned();
}

/// HTTP 指标中间件：挂在已匹配路由的 `route_layer` 上，此时 `MatchedPath` 扩展一定可用。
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

/// `GET /metrics` 处理函数（不做鉴权，生产环境应只在内网 / 监控网段暴露）。
pub async fn handler() -> impl axum::response::IntoResponse {
    (
        [(header::CONTENT_TYPE, METRICS_CONTENT_TYPE)],
        metrics().render(),
    )
}
