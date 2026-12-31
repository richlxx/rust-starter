use ch02_ownership::NoisyDrop;
use ch02_ownership::{borrowed_len, first_word, make_greeting};

fn main() {
    // 1. 默认不可变；需要修改时显式加 mut
    let mut count = 0;
    count += 1;
    println!("count = {count}");

    // 2. shadowing：用新绑定遮蔽同名旧绑定（类型也可以改变）
    let spaces = "   ";
    let spaces = spaces.len();
    println!("spaces = {spaces}");

    // 3. move：String 的所有权从 s 转移给 t，之后 s 不再可用
    let s = String::from("hello");
    let t = s;
    println!("t = {t}");

    // 4. clone：显式深拷贝，原来和新副本都能继续使用
    let a = String::from("hello");
    let b = a.clone();
    println!("a = {a}, b = {b}");

    // 5. 借用：函数只读，不拿走所有权
    println!("len = {}", borrowed_len(&t));
    println!("first word = {}", first_word("hello rust"));

    // 6. 返回新 String：所有权从函数内部移出
    let greeting = make_greeting("Rust");
    println!("greeting = {greeting}");

    // 7. Drop 在作用域结束时自动执行（RAII）
    let _guard = NoisyDrop("main guard");
    println!("main 即将结束");
}
