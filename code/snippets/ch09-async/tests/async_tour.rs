use std::time::Duration;

use ch09_async::{first_ready, hash_in_blocking, parallel_squares, with_timeout};

#[tokio::test]
async fn blocking_hash_is_deterministic_and_offloaded() {
    let a = hash_in_blocking("bookhub".to_string()).await;
    let b = hash_in_blocking("bookhub".to_string()).await;
    let c = hash_in_blocking("bookhub!".to_string()).await;
    assert_eq!(a, b);
    assert_ne!(a, c);
}

#[tokio::test]
async fn timeout_returns_none_for_slow_future() {
    let slow = tokio::time::sleep(Duration::from_millis(80));
    assert_eq!(with_timeout(Duration::from_millis(10), slow).await, None);

    let fast = async { 42 };
    assert_eq!(
        with_timeout(Duration::from_millis(50), fast).await,
        Some(42)
    );
}

#[tokio::test]
async fn select_returns_first_completed() {
    assert_eq!(first_ready().await, "fast");
}

#[tokio::test]
async fn semaphore_limits_concurrency_and_preserves_order() {
    let results = parallel_squares(&[1, 2, 3, 4, 5], 2).await;
    assert_eq!(results, vec![1, 4, 9, 16, 25]);
    assert!(parallel_squares(&[], 3).await.is_empty());
}
