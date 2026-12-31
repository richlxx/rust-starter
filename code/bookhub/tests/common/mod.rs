#[allow(dead_code)]
pub fn test_state() -> bookhub::state::AppState {
    let dir = format!("{}/config", env!("CARGO_MANIFEST_DIR"));
    let config = bookhub::config::AppConfig::load_from(&dir, "dev").expect("测试配置加载失败");
    bookhub::state::AppState::new(config)
}
