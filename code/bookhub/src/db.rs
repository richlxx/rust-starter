//! 数据库连接池与迁移。

use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

use crate::config::DatabaseSection;

/// 按配置创建连接池。连接池是惰性建立连接的：这里不会真的连数据库，
/// 第一个查询才会。需要启动即验证可用性时，可调用 [`ping`]。
pub fn connect(config: &DatabaseSection) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(config.max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect_lazy(&config.url)
}

/// 连通性检查（就绪探针使用）。
pub async fn ping(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(pool)
        .await?;
    Ok(())
}

/// 应用 `migrations/` 目录下的所有迁移（sqlx 用 `_sqlx_migrations` 表记录已执行的版本）。
pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    sqlx::migrate!("./migrations").run(pool).await
}
