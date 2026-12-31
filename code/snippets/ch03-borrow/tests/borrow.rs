use std::cell::RefCell;

use ch03_borrow::{
    Excerpt, boxed_len, longest, parallel_counter, rc_shared_sum, refcell_demo,
    weak_reference_counts,
};

#[test]
fn longest_returns_reference_tied_to_inputs() {
    let a = String::from("long string");
    let b = String::from("short");
    assert_eq!(longest(&a, &b), "long string");
    assert_eq!(longest("abc", "abcdef"), "abcdef");
}

#[test]
fn excerpt_borrows_source_text() {
    let text = String::from("Rust is a systems language. It has no GC.");
    let excerpt = Excerpt::new(&text);
    assert_eq!(excerpt.part, "Rust is a systems language.");
    assert_eq!(excerpt.to_string(), "Rust is a systems language.");
    assert_eq!(Excerpt::new("no period").part, "no period");
}

#[test]
fn smart_pointer_demos() {
    assert_eq!(boxed_len("boxed"), 5);
    assert_eq!(rc_shared_sum(), 6);
    assert_eq!(refcell_demo(), vec![1, 2, 3]);
    assert_eq!(weak_reference_counts(), (1, 1, 2));
}

#[test]
fn mutex_counter_is_thread_safe() {
    assert_eq!(parallel_counter(8, 1000), 8000);
}

#[test]
fn refcell_allows_mutation_through_shared_bindings() {
    let cell = RefCell::new(0);
    let r1 = &cell;
    let r2 = &cell;
    *r1.borrow_mut() += 1; // 临时可变借用，语句结束后释放
    *r2.borrow_mut() += 1;
    assert_eq!(*cell.borrow(), 2);
}
