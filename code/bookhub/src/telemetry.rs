//! 可观测性初始化：日志过滤规则来自 `RUST_LOG`，缺省给出合理的开发默认值。

use tracing_subscriber::EnvFilter;

/// 初始化 tracing 订阅者。后续章节会在这里叠加 JSON 输出、指标与 OpenTelemetry。
pub fn init_telemetry() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("bookhub=debug,tower_http=debug"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}
