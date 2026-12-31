use ch04_types::{Book, LibraryEvent, Pages, Summary, describe, summarize_all};

fn main() {
    let mut book = Book::new("Rust in Action", "Tim McNamara", 456);
    println!("{book}");
    book.retitle("Rust in Action, 2nd Edition");
    println!("{}", book.summarize());
    println!("{}", book.short_summary());

    let page_count = Pages(book.pages);
    println!("页数标记：{page_count:?}");
    assert!(!book.is_long());
    let _marker = ch04_types::ShelfMarker;

    let events = vec![
        LibraryEvent::Added {
            id: 1,
            title: book.title.clone(),
        },
        LibraryEvent::Borrowed {
            id: 1,
            by: "kai".into(),
        },
        LibraryEvent::Returned(1),
        LibraryEvent::Closed,
    ];
    for event in &events {
        println!("{}", describe(event));
    }

    let other = Book::new("Programming Rust", "Jim Blandy", 738);
    for line in summarize_all(&[&book, &other]) {
        println!("- {line}");
    }
}
