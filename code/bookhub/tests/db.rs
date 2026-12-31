use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test]
async fn migrations_create_expected_tables(pool: PgPool) {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables \
         WHERE table_schema = 'public' ORDER BY table_name",
    )
    .fetch_all(&pool)
    .await
    .unwrap();

    for expected in [
        "authors",
        "audit_logs",
        "book_copies",
        "books",
        "categories",
        "daily_stats",
        "loans",
        "reservations",
        "reviews",
        "users",
    ] {
        assert!(tables.contains(&expected.to_string()), "缺少表 {expected}");
    }
}

#[sqlx::test]
async fn schema_enforces_unique_username(pool: PgPool) {
    let sql = "INSERT INTO users (id, username, email, password_hash) VALUES ($1, $2, $3, 'hash')";

    sqlx::query(sql)
        .bind(Uuid::now_v7())
        .bind("alice")
        .bind("alice@example.com")
        .execute(&pool)
        .await
        .unwrap();

    let err = sqlx::query(sql)
        .bind(Uuid::now_v7())
        .bind("alice")
        .bind("alice2@example.com")
        .execute(&pool)
        .await
        .unwrap_err();

    match err {
        sqlx::Error::Database(db_err) => assert_eq!(db_err.code().as_deref(), Some("23505")),
        other => panic!("预期唯一约束冲突，实际为：{other}"),
    }
}

#[sqlx::test]
async fn copy_can_only_have_one_open_loan(pool: PgPool) {
    let user_id = Uuid::now_v7();
    let author_id = Uuid::now_v7();
    let book_id = Uuid::now_v7();
    let copy_id = Uuid::now_v7();

    sqlx::query("INSERT INTO users (id, username, email, password_hash) VALUES ($1, 'bob', 'bob@example.com', 'h')")
        .bind(user_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO authors (id, name) VALUES ($1, 'Author')")
        .bind(author_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO books (id, title, author_id) VALUES ($1, 'Book', $2)")
        .bind(book_id)
        .bind(author_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO book_copies (id, book_id, barcode) VALUES ($1, $2, 'BC-0001')")
        .bind(copy_id)
        .bind(book_id)
        .execute(&pool)
        .await
        .unwrap();

    let insert_loan = "INSERT INTO loans (id, user_id, book_id, copy_id, due_at) \
                       VALUES ($1, $2, $3, $4, now() + interval '30 days')";
    sqlx::query(insert_loan)
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(book_id)
        .bind(copy_id)
        .execute(&pool)
        .await
        .unwrap();

    // 同一副本第二条未归还借阅应被部分唯一索引拦下
    let err = sqlx::query(insert_loan)
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(book_id)
        .bind(copy_id)
        .execute(&pool)
        .await
        .unwrap_err();
    match err {
        sqlx::Error::Database(db_err) => assert_eq!(db_err.code().as_deref(), Some("23505")),
        other => panic!("预期唯一索引冲突，实际为：{other}"),
    }
}
