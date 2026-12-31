use ch01_hello::greet;

fn main() {
    let name = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "Rust".to_string());
    println!("{}", greet(&name));
}
