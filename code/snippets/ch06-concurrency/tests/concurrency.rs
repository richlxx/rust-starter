use ch06_concurrency::{
    async_channel_sum, channel_total_producers, mutex_counter, scoped_sum, send_sync_markers,
    simulated_fetch_all,
};

#[test]
fn scoped_threads_borrow_local_data() {
    assert_eq!(scoped_sum(&[1, 2, 3, 4, 5]), 15);
    assert_eq!(scoped_sum(&[]), 0);
    assert_eq!(scoped_sum(&[-5]), -5);
}

#[test]
fn mutex_protects_shared_counter() {
    assert_eq!(mutex_counter(8, 500), 4000);
    send_sync_markers();
}

#[test]
fn mpsc_counts_all_messages() {
    assert_eq!(channel_total_producers(3, 10), 30);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tokio_tasks_run_concurrently() {
    let results = simulated_fetch_all(&[1, 2, 3, 4]).await;
    assert_eq!(results, vec![10, 20, 30, 40]);
}

#[tokio::test]
async fn async_channel_collects_everything() {
    let expected: usize = (0..2).flat_map(|p| (0..5).map(move |i| p * 100 + i)).sum();
    assert_eq!(async_channel_sum(2, 5).await, expected);
}
