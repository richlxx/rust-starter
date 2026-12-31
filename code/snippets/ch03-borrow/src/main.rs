use ch03_borrow::{Excerpt, longest, parallel_counter};

fn main() {
    let a = String::from("hello");
    let b = String::from("world!");
    println!("longest = {}", longest(&a, &b));

    let text = String::from("First sentence. Second sentence.");
    let excerpt = Excerpt::new(&text);
    println!("excerpt = {excerpt}");

    println!("parallel counter = {}", parallel_counter(4, 10_000));
}
