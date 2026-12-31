use bookhub::cache;
use bookhub::config::AppConfig;
use bookhub::state::AppState;
use redis::aio::ConnectionManager;
use sqlx::PgPool;

#[allow(dead_code)]
pub fn load_test_config() -> AppConfig {
    let dir = format!("{}/config", env!("CARGO_MANIFEST_DIR"));
    AppConfig::load_from(&dir, "dev").expect("测试配置加载失败")
}

async fn test_redis(config: &AppConfig) -> ConnectionManager {
    cache::connect(&config.redis.url)
        .await
        .expect("连接测试 Redis 失败，请先执行 docker compose up -d redis")
}

/// 测试套件共享同一台 Redis 与回环 IP 身份，放宽限流阈值避免用例之间互相触发 429。
/// 专门验证限流的测试请用 `test_state_with_config` 自行指定小阈值。
#[allow(dead_code)]
fn relax_rate_limit(config: &mut AppConfig) {
    config.rate_limit.auth_limit = 1_000_000;
    config.rate_limit.api_limit = 1_000_000;
}

/// 用指定配置与连接池组成测试状态（限流测试用）。
#[allow(dead_code)]
pub async fn test_state_with_config(pool: PgPool, config: AppConfig) -> AppState {
    let redis = test_redis(&config).await;
    AppState::new(config, pool, redis)
}

/// 与指定连接池组成测试状态（`#[sqlx::test]` 注入的 pool 使用这里）。
#[allow(dead_code)]
pub async fn test_state_with(pool: PgPool) -> AppState {
    let mut config = load_test_config();
    relax_rate_limit(&mut config);
    test_state_with_config(pool, config).await
}

/// 惰性数据库连接池：不访问数据库的测试（live、中间件）使用它即可。
#[allow(dead_code)]
pub async fn test_state() -> AppState {
    let mut config = load_test_config();
    relax_rate_limit(&mut config);
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy(&config.database.url)
        .expect("创建惰性连接池失败");
    let redis = test_redis(&config).await;
    AppState::new(config, pool, redis)
}
