use bookhub::config::AppConfig;
use bookhub::state::AppState;
use sqlx::PgPool;

#[allow(dead_code)]
pub fn load_test_config() -> AppConfig {
    let dir = format!("{}/config", env!("CARGO_MANIFEST_DIR"));
    AppConfig::load_from(&dir, "dev").expect("测试配置加载失败")
}

/// 与指定连接池组成测试状态（`#[sqlx::test]` 注入的 pool 使用这里）。
#[allow(dead_code)]
pub fn test_state_with(pool: PgPool) -> AppState {
    AppState::new(load_test_config(), pool)
}

/// 惰性连接池：不访问数据库的测试（live、中间件）使用它即可。
#[allow(dead_code)]
pub fn test_state() -> AppState {
    let config = load_test_config();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy(&config.database.url)
        .expect("创建惰性连接池失败");
    AppState::new(config, pool)
}
