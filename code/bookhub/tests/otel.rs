mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use bookhub::build_router;
use bookhub::telemetry::{LogFormat, TelemetryOptions, init_telemetry_with};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// 假 OTLP/HTTP collector：记录收到的 `(请求行, 请求体)` 并返回 200。
async fn spawn_fake_collector() -> (
    std::net::SocketAddr,
    tokio::sync::mpsc::Receiver<(String, Vec<u8>)>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = tokio::sync::mpsc::channel::<(String, Vec<u8>)>(8);
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut conn, _)) = listener.accept().await else {
                break;
            };
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let header_end = loop {
                    let Ok(read) = conn.read(&mut chunk).await else {
                        return;
                    };
                    if read == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..read]);
                    if let Some(pos) = find(&buf, b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let headers = String::from_utf8_lossy(&buf[..header_end]).to_ascii_lowercase();
                let content_length = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                while buf.len() < header_end + content_length {
                    let Ok(read) = conn.read(&mut chunk).await else {
                        break;
                    };
                    if read == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..read]);
                }
                let body = buf[header_end..].to_vec();
                let request_line = headers.lines().next().unwrap_or_default().to_owned();
                let _ = tx.send((request_line, body)).await;
                let _ = conn
                    .write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-type: application/x-protobuf\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                    )
                    .await;
            });
        }
    });
    (addr, rx, handle)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exports_spans_to_otlp_http_endpoint_with_incoming_traceparent() {
    let (addr, mut collector, collector_task) = spawn_fake_collector().await;

    let guard = init_telemetry_with(TelemetryOptions {
        log_format: LogFormat::Pretty,
        otlp_endpoint: Some(format!("http://{addr}")),
    });

    let state = common::test_state().await;
    let traceparent = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let response = build_router(state)
        .oneshot(
            Request::builder()
                .uri("/health/live")
                .header("traceparent", traceparent)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    // 必须读完响应体：tower-http 的 TraceLayer 会等响应体流结束后才关闭请求 span
    let _ = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();

    // 关闭 Provider 时冲刷批量 span 到假 collector
    guard.shutdown().await;

    let (request_line, body) = tokio::time::timeout(Duration::from_secs(10), collector.recv())
        .await
        .expect("等待 OTLP 导出超时")
        .expect("collector 通道已关闭");
    assert!(
        request_line.starts_with("post /v1/traces"),
        "OTLP/HTTP 应 POST 到 /v1/traces，实际：{request_line}"
    );
    assert!(!body.is_empty(), "OTLP protobuf 请求体不应为空");
    let expected_trace_id: [u8; 16] = [
        0x4b, 0xf9, 0x2f, 0x35, 0x77, 0xb3, 0x4d, 0xa6, 0xa3, 0xce, 0x92, 0x9d, 0x0e, 0x0e, 0x47,
        0x36,
    ];
    assert!(
        find(&body, &expected_trace_id).is_some(),
        "导出的 span 应携带入站 traceparent 的 trace_id"
    );
    collector_task.abort();
}
