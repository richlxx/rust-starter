//! Criterion 微基准：覆盖 BookHub 请求路径上的纯函数（无需启动数据库 / Redis）。
//!
//! 运行：cargo bench -p bookhub --bench hot_paths
//! 报告：target/criterion/report/index.html

use std::hint::black_box;
use std::time::Duration;

use bookhub::cache::jittered_ttl;
use bookhub::idempotency::payload_fingerprint;
use bookhub::modules::loans::model::compute_fine;
use bookhub::pagination::PageQuery;
use bookhub::telemetry::parse_trace_parent;
use chrono::{DateTime, TimeDelta};
use criterion::{Criterion, criterion_group, criterion_main};

fn bench_compute_fine(c: &mut Criterion) {
    let due = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let end = due + TimeDelta::days(3) + TimeDelta::hours(5);
    c.bench_function("compute_fine", |b| {
        b.iter(|| compute_fine(black_box(due), black_box(end), black_box(100)))
    });
}

fn bench_payload_fingerprint(c: &mut Criterion) {
    let body = serde_json::to_vec(&serde_json::json!({
        "book_id": "0193a1b2-7c3d-7e00-8000-000000000001",
        "note": "idempotent borrow request body"
    }))
    .unwrap();
    c.bench_function("payload_fingerprint/64B", |b| {
        b.iter(|| payload_fingerprint(black_box(&body)))
    });
}

fn bench_parse_trace_parent(c: &mut Criterion) {
    let header = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    c.bench_function("parse_trace_parent", |b| {
        b.iter(|| parse_trace_parent(black_box(header)))
    });
}

fn bench_page_normalized(c: &mut Criterion) {
    c.bench_function("page_query_normalized", |b| {
        b.iter(|| {
            let query = PageQuery {
                page: black_box(3),
                page_size: black_box(100),
            };
            query.normalized()
        })
    });
}

fn bench_jittered_ttl(c: &mut Criterion) {
    c.bench_function("jittered_ttl", |b| {
        b.iter(|| jittered_ttl(black_box(300), black_box(60)))
    });
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(30)
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_millis(900));
    targets =
        bench_compute_fine,
        bench_payload_fingerprint,
        bench_parse_trace_parent,
        bench_page_normalized,
        bench_jittered_ttl
}
criterion_main!(benches);
