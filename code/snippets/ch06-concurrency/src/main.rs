use ch06_concurrency::{
    async_channel_sum, channel_total_producers, mutex_counter, scoped_sum, send_sync_markers,
    simulated_fetch_all,
};

#[tokio::main]
async fn main() {
    send_sync_markers();

    let values: Vec<i64> = (1..=100).collect();
    println!("scoped_sum = {}", scoped_sum(&values));
    println!("mutex_counter = {}", mutex_counter(4, 1000));
    println!(
        "channel_total_producers = {}",
        channel_total_producers(3, 10)
    );

    let results = simulated_fetch_all(&[1, 2, 3, 4]).await;
    println!("simulated_fetch_all = {results:?}");
    println!("async_channel_sum = {}", async_channel_sum(3, 10).await);
}
