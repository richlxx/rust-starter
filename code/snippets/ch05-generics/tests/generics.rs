use ch05_generics::{Page, ScoreError, apply_twice, make_counter, parse_score, top_words};

#[test]
fn page_map_transforms_items() {
    let page = Page::new(vec![1, 2, 3], 100);
    let doubled = page.map(|x| x * 2);
    assert_eq!(doubled.items, vec![2, 4, 6]);
    assert_eq!(doubled.total, 100);
    assert_eq!(doubled.len(), 3);
    assert!(!doubled.is_empty());
}

#[test]
fn closures_and_fn_mut() {
    assert_eq!(apply_twice(|x| x + 3, 1), 7);
    let offset = 10;
    assert_eq!(apply_twice(|x| x * offset, 2), 200); // 闭包借用外部变量 offset

    let mut counter = make_counter(5);
    assert_eq!(counter(), 5);
    assert_eq!(counter(), 6);
    assert_eq!(counter(), 7);
}

#[test]
fn iterator_chain_counts_words() {
    let text = "Rust is fast. Rust is safe. Rust is fun!";
    let top = top_words(text, 2);
    // is 与 rust 各出现 3 次；频率相同时按字典序排，is 在 rust 之前
    assert_eq!(top[0], ("is".to_string(), 3));
    assert_eq!(top[1], ("rust".to_string(), 3));
    assert_eq!(top_words("hello", 5).len(), 1);
    assert!(top_words("", 5).is_empty());
}

#[test]
fn result_and_question_mark() {
    assert_eq!(parse_score(" 88 "), Ok(88));
    assert_eq!(parse_score("100"), Ok(100));
    assert_eq!(parse_score("101"), Err(ScoreError::OutOfRange(101)));
    assert_eq!(parse_score("-1"), Err(ScoreError::OutOfRange(-1)));
    assert_eq!(
        parse_score("abc"),
        Err(ScoreError::NotANumber {
            input: "abc".to_string()
        })
    );
}
