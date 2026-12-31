//! 可观测性初始化：结构化日志（pretty / JSON）、OpenTelemetry 链路追踪导出与 W3C TraceContext 解析。
//!
//! 环境变量：
//! - `RUST_LOG`：日志过滤规则（缺省 `bookhub=debug,tower_http=debug`）
//! - `LOG_FORMAT`：`json` 时输出 JSON 行日志，其余为人类可读格式
//! - `OTEL_EXPORTER_OTLP_ENDPOINT`：设置后启用 OTLP/HTTP 追踪导出（如 `http://localhost:4318`）

use std::env;
use std::time::Duration;

use axum::http::HeaderMap;
use opentelemetry::trace::{
    SpanContext, TraceContextExt as _, TraceFlags, TraceId, TraceState, TracerProvider as _,
};
use opentelemetry::{Context, SpanId};
use opentelemetry_otlp::{SpanExporter, WithExportConfig as _};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::trace::SdkTracerProvider;
use tracing_opentelemetry::{OpenTelemetryLayer, OpenTelemetrySpanExt as _};
use tracing_subscriber::filter::EnvFilter;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::Layer;
use tracing_subscriber::Registry;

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
    /// OTLP/HTTP 基础地址（如 `http://localhost:4318`）；为 `None` 时只记录本地日志，不导出追踪。
    pub otlp_endpoint: Option<String>,
}

impl TelemetryOptions {
    pub fn from_env() -> Self {
        let log_format = env::var("LOG_FORMAT")
            .map(|value| LogFormat::parse(&value))
            .unwrap_or_default();
        let otlp_endpoint = env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        Self {
            log_format,
            otlp_endpoint,
        }
    }
}

/// 遥测句柄：持有 OpenTelemetry Provider，进程退出前调用 [`TelemetryGuard::shutdown`] 冲刷未导出的 span。
pub struct TelemetryGuard {
    tracer_provider: Option<SdkTracerProvider>,
}

impl TelemetryGuard {
    pub async fn shutdown(mut self) {
        let Some(provider) = self.tracer_provider.take() else {
            return;
        };
        // Provider 内部持有阻塞式 HTTP 客户端，放到阻塞线程池关闭，避免在异步上下文里析构 runtime。
        let _ = tokio::task::spawn_blocking(move || {
            let _ = provider.shutdown();
        })
        .await;
    }
}

/// 按环境变量初始化遥测。
pub fn init_telemetry() -> TelemetryGuard {
    init_telemetry_with(TelemetryOptions::from_env())
}

/// 使用显式选项初始化 tracing 订阅者（测试可注入假 OTLP 地址）。
pub fn init_telemetry_with(options: TelemetryOptions) -> TelemetryGuard {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("bookhub=debug,tower_http=debug"));

    let tracer_provider = options
        .otlp_endpoint
        .as_deref()
        .and_then(|endpoint| match build_tracer_provider(endpoint) {
            Ok(provider) => Some(provider),
            Err(err) => {
                eprintln!("初始化 OpenTelemetry 失败，已禁用追踪导出：{err}");
                None
            }
        });

    let provider_for_subscriber = tracer_provider.clone();
    match options.log_format {
        LogFormat::Json => init_subscriber(
            tracing_subscriber::fmt::layer()
                .json()
                .flatten_event(true)
                .with_current_span(true)
                .with_span_list(false),
            provider_for_subscriber,
            filter,
        ),
        LogFormat::Pretty => init_subscriber(
            tracing_subscriber::fmt::layer(),
            provider_for_subscriber,
            filter,
        ),
    }

    TelemetryGuard { tracer_provider }
}

/// 泛型函数让 `fmt::Layer` 与 `OpenTelemetryLayer` 在具体类型层面组合，避免 `Box<dyn Layer<_>>` 固定 Subscriber 类型。
/// EnvFilter 放在最后，作为全局过滤器同时作用于日志与 OTel 两个层。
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

/// 从 `traceparent` 请求头解析 W3C TraceContext，返回携带远端父 Span 的 OTel Context。
///
/// 格式：`version-trace_id-parent_id-flags`，如 `00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01`。
pub fn extract_trace_parent(headers: &HeaderMap) -> Option<Context> {
    let raw = headers.get("traceparent")?.to_str().ok()?;
    parse_trace_parent(raw)
}

pub fn parse_trace_parent(raw: &str) -> Option<Context> {
    let mut parts = raw.trim().split('-');
    let version = parts.next()?;
    let trace_id = parts.next()?;
    let parent_id = parts.next()?;
    let flags = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let is_hex = |value: &str| value.bytes().all(|byte| byte.is_ascii_hexdigit());
    if version.len() != 2 || !is_hex(version) {
        return None;
    }
    if trace_id.len() != 32 || !is_hex(trace_id) {
        return None;
    }
    if parent_id.len() != 16 || !is_hex(parent_id) {
        return None;
    }
    if flags.len() != 2 || !is_hex(flags) {
        return None;
    }

    let trace_id = TraceId::from_hex(trace_id).ok()?;
    let parent_id = SpanId::from_hex(parent_id).ok()?;
    if trace_id == TraceId::INVALID || parent_id == SpanId::INVALID {
        return None;
    }
    let flags = u8::from_str_radix(flags, 16).ok()?;
    let span_context = SpanContext::new(
        trace_id,
        parent_id,
        TraceFlags::new(flags),
        true,
        TraceState::default(),
    );
    Some(Context::new().with_remote_span_context(span_context))
}

/// 若请求带有合法的 `traceparent`，把它的 Span 设为当前 tracing span 的父上下文。
pub fn apply_trace_parent(span: &tracing::Span, headers: &HeaderMap) {
    if let Some(parent) = extract_trace_parent(headers) {
        // 忽略非法父上下文；OpenTelemetrySpanExt::set_parent 只在 subscriber 未启用 OTel 时返回错误
        let _ = span.set_parent(parent);
    }
}

/// 把 trace_id 写入 tracing span 的 `trace_id` 字段（需在创建 span 时声明该字段）。
///
/// 优先取 OpenTelemetry 生成 / 继承的 trace_id；未启用 OTLP 导出时退化为入站 `traceparent`
/// 中的 trace_id，若也没有则生成一个本地随机 ID，保证 JSON 日志始终可按 trace_id 聚合。
pub fn record_trace_id(span: &tracing::Span, headers: &HeaderMap) {
    let context = span.context();
    let span_ref = context.span();
    let span_context = span_ref.span_context();
    if span_context.is_valid() {
        span.record("trace_id", span_context.trace_id().to_string());
        return;
    }
    if let Some(parent) = extract_trace_parent(headers) {
        let span_ref = parent.span();
        let trace_id = span_ref.span_context().trace_id();
        span.record("trace_id", trace_id.to_string());
        return;
    }
    span.record("trace_id", uuid::Uuid::now_v7().simple().to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_format_parses_json_case_insensitively() {
        assert_eq!(LogFormat::parse("json"), LogFormat::Json);
        assert_eq!(LogFormat::parse(" JSON "), LogFormat::Json);
        assert_eq!(LogFormat::parse("pretty"), LogFormat::Pretty);
        assert_eq!(LogFormat::parse(""), LogFormat::Pretty);
    }

    #[test]
    fn trace_parent_accepts_valid_w3c_header() {
        let raw = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let context = parse_trace_parent(raw).expect("合法 traceparent 应被解析");
        let span_context = context.span().span_context().clone();
        assert_eq!(
            span_context.trace_id().to_string(),
            "4bf92f3577b34da6a3ce929d0e0e4736"
        );
        assert_eq!(
            span_context.span_id().to_string(),
            "00f067aa0ba902b7"
        );
        assert!(span_context.is_remote());
        assert!(span_context.trace_flags().is_sampled());
    }

    #[test]
    fn trace_parent_rejects_malformed_headers() {
        assert!(parse_trace_parent("").is_none());
        assert!(parse_trace_parent("00-short-00f067aa0ba902b7-01").is_none());
        assert!(
            parse_trace_parent("00-zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz-00f067aa0ba902b7-01").is_none()
        );
        // 全零 trace_id 不是合法 TraceId
        assert!(parse_trace_parent(
            "00-00000000000000000000000000000000-00f067aa0ba902b7-01"
        )
        .is_none());
        assert!(parse_trace_parent(
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-extra"
        )
        .is_none());
    }
}
