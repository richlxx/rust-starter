//! Redis 工具层：连接管理、缓存读写、重建互斥锁与 key 命名约定。
//!
//! 后续章节会在这里继续扩展限流、幂等键等能力。

use redis::aio::ConnectionManager;
use redis::{AsyncCommands, Client};
use uuid::Uuid;

/// 图书详情的缓存 TTL 基数（秒）与随机抖动上限（秒）：防止大量 key 同时过期引发雪崩。
pub const BOOK_DETAIL_TTL_SECS: u64 = 300;
pub const BOOK_DETAIL_TTL_JITTER_SECS: u64 = 60;
/// 负缓存（图书不存在）的 TTL：防穿透，不宜过长以免新书长时间 404。
pub const BOOK_MISSING_TTL_SECS: u64 = 60;
/// 热门图书榜缓存 TTL。
pub const HOT_BOOKS_TTL_SECS: u64 = 300;
pub const HOT_BOOKS_TTL_JITTER_SECS: u64 = 60;
/// 缓存重建互斥锁的过期时间（毫秒）：防止持有者崩溃后锁永不释放。
pub const CACHE_LOCK_TTL_MS: u64 = 3_000;

/// 负缓存的标记值：`serde_json` 中 `Option::<T>::None` 序列化为 `null`。
pub const MISSING_MARKER: &str = "null";

/// 所有缓存 key 统一带 `bookhub:` 前缀，便于隔离与排查。
pub fn book_detail_key(book_id: Uuid) -> String {
    format!("bookhub:book:{book_id}:detail")
}

pub fn book_detail_lock_key(book_id: Uuid) -> String {
    format!("bookhub:lock:book:{book_id}:detail")
}

pub fn hot_books_key(limit: usize) -> String {
    format!("bookhub:books:hot:{limit}")
}

/// 给 TTL 叠加 0..=jitter 秒的伪随机抖动。
pub fn jittered_ttl(base_secs: u64, jitter_secs: u64) -> u64 {
    if jitter_secs == 0 {
        return base_secs;
    }
    let byte = Uuid::new_v4().as_bytes()[0];
    base_secs + u64::from(byte) % (jitter_secs + 1)
}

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

pub async fn get(
    redis: &ConnectionManager,
    key: &str,
) -> Result<Option<String>, redis::RedisError> {
    let mut conn = redis.clone();
    let value: Option<String> = conn.get(key).await?;
    Ok(value)
}

pub async fn set_ex(
    redis: &ConnectionManager,
    key: &str,
    value: &str,
    ttl_secs: u64,
) -> Result<(), redis::RedisError> {
    let mut conn = redis.clone();
    let _: () = conn.set_ex(key, value, ttl_secs).await?;
    Ok(())
}

pub async fn del(redis: &ConnectionManager, key: &str) -> Result<(), redis::RedisError> {
    let mut conn = redis.clone();
    let _: i64 = conn.del(key).await?;
    Ok(())
}

/// `SET key value NX PX ttl_ms`：仅当 key 不存在时设置成功，用作重建互斥锁（单飞）。
pub async fn set_nx_px(
    redis: &ConnectionManager,
    key: &str,
    value: &str,
    ttl_ms: u64,
) -> Result<bool, redis::RedisError> {
    let mut conn = redis.clone();
    let result: Option<String> = redis::cmd("SET")
        .arg(key)
        .arg(value)
        .arg("NX")
        .arg("PX")
        .arg(ttl_ms)
        .query_async(&mut conn)
        .await?;
    Ok(result.is_some())
}

/// 写路径失效：尽力删除图书详情缓存，失败只记日志，不影响数据库写入结果。
pub async fn invalidate_book(redis: &ConnectionManager, book_id: Uuid) {
    let key = book_detail_key(book_id);
    if let Err(err) = del(redis, &key).await {
        tracing::warn!(error = ?err, %book_id, "删除图书详情缓存失败");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jittered_ttl_stays_in_range() {
        for _ in 0..100 {
            let ttl = jittered_ttl(300, 60);
            assert!((300..=360).contains(&ttl), "ttl={ttl} 超出范围");
        }
        assert_eq!(jittered_ttl(300, 0), 300);
    }

    #[test]
    fn keys_are_namespaced() {
        let id = Uuid::nil();
        assert_eq!(
            book_detail_key(id),
            "bookhub:book:00000000-0000-0000-0000-000000000000:detail"
        );
        assert_eq!(hot_books_key(10), "bookhub:books:hot:10");
    }
}
