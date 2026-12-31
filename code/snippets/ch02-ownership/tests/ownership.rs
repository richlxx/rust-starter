use ch02_ownership::{
    NoisyDrop, borrowed_len, duplicated, first_word, make_greeting, take_and_len,
};
use std::mem::size_of;

#[test]
fn move_transfers_ownership_into_function() {
    let s = String::from("ownership");
    assert_eq!(take_and_len(s), 9);
}

#[test]
fn copy_types_are_copied_not_moved() {
    let a = 42i32;
    let b = a;
    assert_eq!(a, b); // a 仍然可用，因为 i32 实现了 Copy
    assert_eq!(size_of::<i32>(), 4);
    assert_eq!(size_of::<&str>(), 16); // 胖指针：指针 + 长度
}

#[test]
fn clone_makes_an_independent_copy() {
    let original = make_greeting("Rust");
    let copy = original.clone();
    assert_eq!(original, copy);
    assert_ne!(original.as_ptr(), copy.as_ptr());
    assert_eq!(duplicated("abc"), "abc");
}

#[test]
fn borrow_does_not_take_ownership() {
    let s = String::from("borrowed");
    assert_eq!(borrowed_len(&s), 8);
    assert_eq!(borrowed_len("literal"), 7);
    assert_eq!(s.len(), 8); // s 仍归调用者所有
}

#[test]
fn first_word_returns_slice_into_original() {
    let sentence = String::from("hello world");
    let word = first_word(&sentence);
    assert_eq!(word, "hello");
    assert_eq!(first_word("single"), "single");
    // 切片与原字符串共享同一块内存
    assert_eq!(word.as_ptr(), sentence.as_ptr());
}

#[test]
fn drop_runs_at_end_of_scope() {
    let _guard = NoisyDrop("test guard");
    println!("scope is about to end");
}
