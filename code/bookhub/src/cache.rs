//! Redis 连接与基础操作封装。后续章节会在这里扩展缓存、限流与幂等键。

use redis::aio::ConnectionManager;
use redis::Client;

/// 创建 Redis 连接管理器：内部自动重连、可廉价克隆、可跨任务共享。
pub async fn connect(url: &str) -> Result<ConnectionManager, redis::RedisError> {
    let client = Client::open(url)?;
    client.get_connection_manager().await
}

/// 连通性检查（就绪探针使用）。
pub async fn ping(redis: &ConnectionManager) -> Result<(), redis::RedisError> {
    let mut conn = redis.clone();
    redis::cmd("PING").query_async::<String>(&mut conn).await?;
    Ok(())
}
