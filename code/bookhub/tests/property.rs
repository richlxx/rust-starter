//! 属性测试（Property-Based Testing）：不写具体输入样例，而是描述对任意输入都应成立的**性质**，
//! 由 proptest 自动生成大量随机输入（失败时自动收缩到最小反例）。

use bookhub::cache::jittered_ttl;
use bookhub::idempotency::payload_fingerprint;
use bookhub::modules::loans::model::compute_fine;
use bookhub::pagination::PageQuery;
use bookhub::telemetry::parse_trace_parent;
use chrono::{DateTime, TimeDelta};
use opentelemetry::trace::TraceContextExt as _;
use proptest::prelude::*;

fn fixed_due() -> DateTime<chrono::Utc> {
    DateTime::from_timestamp(1_800_000_000, 0).unwrap()
}

proptest! {
    /// 逾期罚金：到期前为 0；逾期后恰为「向上取整天数 × 日罚金」，且随结束时间单调不减。
    #[test]
    fn compute_fine_matches_ceiling_days_and_is_monotonic(
        daily in 0_i64..=10_000,
        extra_secs in 0_i64..=(400 * 86_400),
        extra_nanos in 0_i64..1_000_000_000,
    ) {
        let due = fixed_due();
        let end = due + TimeDelta::seconds(extra_secs) + TimeDelta::nanoseconds(extra_nanos);
        let fine = compute_fine(due, end, daily);
        prop_assert!(fine >= 0);

        let overdue = end - due;
        let expected_days = if overdue <= TimeDelta::zero() {
            0
        } else {
            let full_days = overdue.num_days();
            if overdue - TimeDelta::days(full_days) > TimeDelta::zero() {
                full_days + 1
            } else {
                full_days
            }
        };
        prop_assert_eq!(fine, expected_days * daily);

        // 单调性：更晚的时间不会产生更少的罚金
        let later = end + TimeDelta::seconds(86_400);
        prop_assert!(compute_fine(due, later, daily) >= fine);
    }

    /// 逾期不足 1 秒也必须按 1 天计（回归：旧实现用 num_seconds() 会算出 0）。
    #[test]
    fn compute_fine_counts_subsecond_overdue_as_one_day(nanos in 1_i64..1_000_000_000) {
        let due = fixed_due();
        let end = due + TimeDelta::nanoseconds(nanos);
        prop_assert_eq!(compute_fine(due, end, 100), 100);
    }

    /// 幂等请求指纹：长度固定 16 位小写十六进制、同输入确定、追加字节必然改变指纹。
    #[test]
    fn payload_fingerprint_is_deterministic_and_differs_on_change(
        bytes in proptest::collection::vec(any::<u8>(), 0..=64),
        extra in any::<u8>(),
    ) {
        let first = payload_fingerprint(&bytes);
        prop_assert_eq!(first.len(), 16);
        prop_assert!(first.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        prop_assert_eq!(first.clone(), payload_fingerprint(&bytes));

        let mut changed = bytes.clone();
        changed.push(extra);
        prop_assert_ne!(first, payload_fingerprint(&changed));
    }

    /// 分页参数规范化：page >= 1，page_size 落在 1..=50，offset 与规范化结果一致且非负。
    #[test]
    fn page_query_normalization_invariants(page in any::<u32>(), page_size in any::<u32>()) {
        let query = PageQuery { page, page_size };
        let (normalized_page, normalized_size) = query.normalized();
        prop_assert!(normalized_page >= 1);
        prop_assert!((1..=50).contains(&normalized_size));
        if page >= 1 {
            prop_assert_eq!(normalized_page, page);
        }
        prop_assert_eq!(
            query.offset(normalized_page, normalized_size),
            i64::from(normalized_page - 1) * i64::from(normalized_size)
        );
    }

    /// 缓存 TTL 抖动始终落在 [base, base + jitter] 区间；jitter = 0 时恒等于 base。
    #[test]
    fn jittered_ttl_stays_in_bounds(base in 0_u64..=100_000, jitter in 0_u64..=100_000) {
        let ttl = jittered_ttl(base, jitter);
        prop_assert!(ttl >= base);
        prop_assert!(ttl <= base + jitter);
        prop_assert_eq!(jittered_ttl(base, 0), base);
    }

    /// 合法 W3C traceparent 往返解析：trace_id / span_id / flags 完整保留。
    #[test]
    fn trace_parent_roundtrip(
        trace_id in (1_u128..).prop_map(|v| v & ((1_u128 << 127) - 1)).prop_filter("non-zero", |v| *v != 0),
        span_id in 1_u64..,
        flags in any::<u8>(),
    ) {
        let header = format!("00-{trace_id:032x}-{span_id:016x}-{flags:02x}");
        let context = parse_trace_parent(&header);
        prop_assert!(context.is_some());
        let context = context.unwrap();
        let span_ref = context.span();
        let span_context = span_ref.span_context();
        prop_assert_eq!(span_context.trace_id().to_string(), format!("{trace_id:032x}"));
        prop_assert_eq!(span_context.span_id().to_string(), format!("{span_id:016x}"));
        prop_assert_eq!(span_context.trace_flags().to_u8(), flags);
    }
}
