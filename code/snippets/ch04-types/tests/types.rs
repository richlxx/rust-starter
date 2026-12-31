use ch04_types::{
    Book, LibraryEvent, Summary, describe, find_book, largest, notify, require_book, summarize_all,
};

fn shelf() -> Vec<Book> {
    vec![
        Book::new("The Rust Programming Language", "Steve Klabnik", 560),
        Book::new("Programming Rust", "Jim Blandy", 738),
        Book::new("Rust in Action", "Tim McNamara", 456),
    ]
}

#[test]
fn struct_methods_and_ownership() {
    let mut book = Book::new("Rust in Action", "Tim McNamara", 456);
    assert!(!book.is_long());
    book.retitle("Rust in Action, 2nd Edition");
    assert_eq!(book.title, "Rust in Action, 2nd Edition");
    let title = book.into_title();
    assert_eq!(title, "Rust in Action, 2nd Edition");
}

#[test]
fn display_and_summary_default_method() {
    let book = Book::new("Programming Rust", "Jim Blandy", 738);
    assert_eq!(book.to_string(), "《Programming Rust》(Jim Blandy, 738 页)");
    assert!(book.summarize().contains("Jim Blandy"));
    assert!(book.is_long());
    assert_eq!(book.short_summary(), "Jim Blandy 写了《Progra…");
}

#[test]
fn enum_pattern_matching() {
    assert_eq!(
        describe(&LibraryEvent::Added {
            id: 1,
            title: "Rust".into()
        }),
        "#1 入库：Rust"
    );
    assert_eq!(
        describe(&LibraryEvent::Borrowed {
            id: 2,
            by: "admin".into()
        }),
        "#2 由管理员 admin 借出"
    );
    assert_eq!(
        describe(&LibraryEvent::Borrowed {
            id: 2,
            by: "kai".into()
        }),
        "#2 被 kai 借走"
    );
    assert_eq!(describe(&LibraryEvent::Returned(3)), "#3 已归还");
    assert_eq!(describe(&LibraryEvent::Closed), "今日闭馆");
}

#[test]
fn option_and_result_handling() {
    let books = shelf();
    let found = find_book(&books, "Programming Rust");
    assert!(found.is_some());
    assert_eq!(found.unwrap().pages, 738);
    assert!(find_book(&books, "不存在").is_none());
    assert!(require_book(&books, "不存在").is_err());
    assert_eq!(
        require_book(&books, "Rust in Action").unwrap().author,
        "Tim McNamara"
    );
}

#[test]
fn static_and_dynamic_dispatch() {
    let books = shelf();
    assert!(notify(&books[0]).starts_with("公告："));
    let all = summarize_all(&[&books[0], &books[1]]);
    assert_eq!(all.len(), 2);
    assert!(all[1].contains("Programming Rust"));
}

#[test]
fn generic_largest() {
    assert_eq!(largest(&[3, 1, 4, 1, 5]), Some(5));
    assert_eq!(largest(&["apple", "pear", "fig"]), Some("pear"));
    assert_eq!(largest::<i32>(&[]), None);
}
