use std::process::Command;

#[test]
fn binary_prints_greeting_for_argument() {
    let exe = env!("CARGO_BIN_EXE_ch01-hello");
    let out = Command::new(exe)
        .arg("Cargo")
        .output()
        .expect("运行 ch01-hello 失败");
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "你好，Cargo！");
}

#[test]
fn binary_defaults_to_rust_when_no_argument() {
    let exe = env!("CARGO_BIN_EXE_ch01-hello");
    let out = Command::new(exe).output().expect("运行 ch01-hello 失败");
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "你好，Rust！");
}
