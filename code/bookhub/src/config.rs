//! 强类型配置：启动时一次性加载、校验，之后只读共享。

use std::path::PathBuf;

use config::{Config as RawConfig, ConfigError, Environment, File};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct AppConfig {
    pub app: AppSection,
    pub database: DatabaseSection,
    pub redis: RedisSection,
    pub auth: AuthSection,
    pub loan: LoanSection,
    pub storage: StorageSection,
    pub rate_limit: RateLimitSection,
    pub jobs: JobsSection,
    pub cors: CorsSection,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AppSection {
    pub host: String,
    pub port: u16,
    pub env: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DatabaseSection {
    pub url: String,
    pub max_connections: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RedisSection {
    pub url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AuthSection {
    pub jwt_secret: String,
    pub access_token_ttl_minutes: i64,
    pub refresh_token_ttl_days: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LoanSection {
    pub max_active_loans: i64,
    pub loan_days: i64,
    pub max_renews: i32,
    pub daily_fine_cents: i64,
    pub reservation_hold_days: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StorageSection {
    /// 封面上传目录（相对工作目录）
    pub uploads_dir: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RateLimitSection {
    pub auth_limit: u32,
    pub auth_window_secs: u64,
    pub api_limit: u32,
    pub api_window_secs: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct JobsSection {
    pub enabled: bool,
    pub overdue_scan_interval_secs: u64,
    pub reservation_sweep_interval_secs: u64,
    pub stats_rollup_interval_secs: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CorsSection {
    /// 允许跨域的前端源列表；包含 `"*"` 表示任意源（仅限开发环境）
    pub allowed_origins: Vec<String>,
}

impl AppConfig {
    /// 从 `config/` 目录加载配置；环境由 `BOOKHUB_ENV` 指定（默认 `dev`）。
    pub fn load() -> Result<Self, ConfigError> {
        let env = std::env::var("BOOKHUB_ENV").unwrap_or_else(|_| "dev".to_owned());
        let dir = std::env::var("BOOKHUB_CONFIG_DIR").unwrap_or_else(|_| "config".to_owned());
        Self::load_from(&dir, &env)
    }

    /// 显式指定配置目录与环境，便于测试与多环境部署。
    pub fn load_from(dir: &str, env: &str) -> Result<Self, ConfigError> {
        let _ = dotenvy::dotenv();
        let base = PathBuf::from(dir);
        let raw = RawConfig::builder()
            .add_source(File::from(base.join("default.toml")))
            .add_source(File::from(base.join(format!("{env}.toml"))).required(false))
            .add_source(Environment::with_prefix("BOOKHUB").separator("__"))
            .build()?;
        let config: AppConfig = raw.try_deserialize()?;
        config.validate()?;
        Ok(config)
    }

    /// 监听地址，例如 `127.0.0.1:3000`。
    pub fn addr(&self) -> String {
        format!("{}:{}", self.app.host, self.app.port)
    }

    pub fn is_production(&self) -> bool {
        self.app.env == "prod"
    }

    /// 启动期校验：配置错误应该让进程启动失败，而不是运行到一半才暴露。
    fn validate(&self) -> Result<(), ConfigError> {
        if self.app.port == 0 {
            return Err(ConfigError::Message("app.port 不能为 0".into()));
        }
        if self.auth.jwt_secret.len() < 32 {
            return Err(ConfigError::Message(
                "auth.jwt_secret 至少需要 32 字节（可用 openssl rand -hex 32 生成）".into(),
            ));
        }
        if self.auth.access_token_ttl_minutes <= 0 || self.auth.refresh_token_ttl_days <= 0 {
            return Err(ConfigError::Message("auth 令牌有效期必须为正数".into()));
        }
        if self.database.max_connections == 0 {
            return Err(ConfigError::Message(
                "database.max_connections 必须大于 0".into(),
            ));
        }
        if self.loan.max_active_loans <= 0 || self.loan.loan_days <= 0 {
            return Err(ConfigError::Message(
                "loan.max_active_loans 与 loan.loan_days 必须大于 0".into(),
            ));
        }
        if self.loan.daily_fine_cents < 0 || self.loan.reservation_hold_days <= 0 {
            return Err(ConfigError::Message(
                "loan.daily_fine_cents 不能为负，reservation_hold_days 必须大于 0".into(),
            ));
        }
        if self.rate_limit.auth_limit == 0
            || self.rate_limit.auth_window_secs == 0
            || self.rate_limit.api_limit == 0
            || self.rate_limit.api_window_secs == 0
        {
            return Err(ConfigError::Message(
                "rate_limit 的阈值与窗口必须大于 0".into(),
            ));
        }
        if self.jobs.overdue_scan_interval_secs == 0
            || self.jobs.reservation_sweep_interval_secs == 0
            || self.jobs.stats_rollup_interval_secs == 0
        {
            return Err(ConfigError::Message("jobs 的定时间隔必须大于 0".into()));
        }
        if self.cors.allowed_origins.is_empty()
            || self
                .cors
                .allowed_origins
                .iter()
                .any(|origin| origin.trim().is_empty())
        {
            return Err(ConfigError::Message("cors.allowed_origins 不能为空".into()));
        }
        if self.is_production() {
            if self.auth.jwt_secret == "dev-only-secret-change-me-in-production-0123456789" {
                return Err(ConfigError::Message(
                    "生产环境禁止使用默认开发 JWT 密钥，请通过环境变量或 prod.toml 配置独立密钥"
                        .into(),
                ));
            }
            if self
                .cors
                .allowed_origins
                .iter()
                .any(|origin| origin.trim() == "*")
            {
                return Err(ConfigError::Message(
                    "生产环境禁止 cors.allowed_origins 使用通配符 *".into(),
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_dir() -> String {
        format!("{}/config", env!("CARGO_MANIFEST_DIR"))
    }

    #[test]
    fn loads_default_config() {
        let cfg = AppConfig::load_from(&config_dir(), "dev").expect("默认配置应能加载");
        assert_eq!(cfg.app.host, "127.0.0.1");
        assert_eq!(cfg.app.port, 3000);
        assert_eq!(cfg.addr(), "127.0.0.1:3000");
        assert_eq!(cfg.loan.max_active_loans, 5);
        assert_eq!(cfg.rate_limit.auth_limit, 10);
        assert_eq!(cfg.rate_limit.api_limit, 120);
        assert!(cfg.jobs.enabled);
        assert_eq!(cfg.jobs.overdue_scan_interval_secs, 60);
        assert!(
            cfg.cors
                .allowed_origins
                .contains(&"http://localhost:3000".to_owned())
        );
        assert!(!cfg.is_production());
    }

    #[test]
    fn rejects_short_jwt_secret() {
        let mut cfg: AppConfig = RawConfig::builder()
            .add_source(File::from(PathBuf::from(config_dir()).join("default.toml")))
            .build()
            .unwrap()
            .try_deserialize()
            .unwrap();
        cfg.auth.jwt_secret = "too-short".into();
        let err = cfg.validate().unwrap_err();
        assert!(err.to_string().contains("jwt_secret"));
    }

    #[test]
    fn production_rejects_default_secret_and_wildcard_cors() {
        let mut cfg: AppConfig = RawConfig::builder()
            .add_source(File::from(PathBuf::from(config_dir()).join("default.toml")))
            .build()
            .unwrap()
            .try_deserialize()
            .unwrap();
        cfg.app.env = "prod".into();
        let err = cfg.validate().unwrap_err();
        assert!(err.to_string().contains("默认开发 JWT 密钥"));

        cfg.auth.jwt_secret = "a-very-strong-production-secret-0123456789".into();
        cfg.cors.allowed_origins = vec!["*".into()];
        let err = cfg.validate().unwrap_err();
        assert!(err.to_string().contains("通配符"));

        cfg.cors.allowed_origins = vec!["https://bookhub.example.com".into()];
        assert!(cfg.validate().is_ok());
    }
}
