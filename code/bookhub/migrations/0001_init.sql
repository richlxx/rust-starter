-- BookHub 初始库表：用户、作者、分类、图书、副本、借阅、预约、评论、审计日志、每日统计
-- 主键统一使用 UUID（应用侧生成 UUID v7，时间有序、索引友好）；金额统一用整数“分”；时间统一 TIMESTAMPTZ。

CREATE TABLE users (
    id            UUID PRIMARY KEY,
    username      VARCHAR(32)  NOT NULL UNIQUE,
    email         VARCHAR(255) NOT NULL UNIQUE,
    password_hash TEXT         NOT NULL,
    role          VARCHAR(16)  NOT NULL DEFAULT 'member' CHECK (role IN ('member', 'admin')),
    status        VARCHAR(16)  NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'disabled')),
    created_at    TIMESTAMPTZ  NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ  NOT NULL DEFAULT now()
);

CREATE TABLE authors (
    id         UUID PRIMARY KEY,
    name       VARCHAR(120) NOT NULL,
    bio        TEXT         NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ  NOT NULL DEFAULT now()
);

CREATE TABLE categories (
    id         UUID PRIMARY KEY,
    name       VARCHAR(60) NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE books (
    id             UUID PRIMARY KEY,
    isbn           VARCHAR(20) UNIQUE,
    title          VARCHAR(200) NOT NULL,
    author_id      UUID         NOT NULL REFERENCES authors(id) ON DELETE RESTRICT,
    category_id    UUID         REFERENCES categories(id) ON DELETE SET NULL,
    publisher      VARCHAR(120),
    published_year SMALLINT,
    description    TEXT         NOT NULL DEFAULT '',
    cover_url      TEXT,
    rating_sum     INTEGER      NOT NULL DEFAULT 0,
    rating_count   INTEGER      NOT NULL DEFAULT 0,
    created_at     TIMESTAMPTZ  NOT NULL DEFAULT now(),
    updated_at     TIMESTAMPTZ  NOT NULL DEFAULT now()
);
CREATE INDEX books_title_idx    ON books (lower(title));
CREATE INDEX books_author_idx   ON books (author_id);
CREATE INDEX books_category_idx ON books (category_id);

-- 实体副本：库存 = 状态为 available 的副本数量
CREATE TABLE book_copies (
    id         UUID PRIMARY KEY,
    book_id    UUID        NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    barcode    VARCHAR(40) NOT NULL UNIQUE,
    status     VARCHAR(16) NOT NULL DEFAULT 'available'
               CHECK (status IN ('available', 'borrowed', 'lost', 'repair')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX book_copies_book_status_idx ON book_copies (book_id, status);

CREATE TABLE loans (
    id                 UUID PRIMARY KEY,
    user_id            UUID        NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    book_id            UUID        NOT NULL REFERENCES books(id) ON DELETE RESTRICT,
    copy_id            UUID        NOT NULL REFERENCES book_copies(id) ON DELETE RESTRICT,
    status             VARCHAR(16) NOT NULL DEFAULT 'active'
                       CHECK (status IN ('active', 'returned', 'overdue')),
    borrowed_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    due_at             TIMESTAMPTZ NOT NULL,
    returned_at        TIMESTAMPTZ,
    renew_count        INTEGER     NOT NULL DEFAULT 0,
    overdue_fine_cents INTEGER     NOT NULL DEFAULT 0,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (returned_at IS NULL OR status = 'returned')
);
CREATE INDEX loans_user_status_idx ON loans (user_id, status);
-- 同一副本同时只能有一条未归还的借阅记录（active / overdue 都算未归还）
CREATE UNIQUE INDEX loans_copy_open_unique ON loans (copy_id) WHERE status IN ('active', 'overdue');
-- 逾期扫描任务按到期时间查找未归还记录
CREATE INDEX loans_open_due_idx ON loans (due_at) WHERE status IN ('active', 'overdue');

CREATE TABLE reservations (
    id         UUID PRIMARY KEY,
    book_id    UUID        NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    user_id    UUID        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    status     VARCHAR(16) NOT NULL DEFAULT 'waiting'
               CHECK (status IN ('waiting', 'ready', 'fulfilled', 'cancelled', 'expired')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    ready_at   TIMESTAMPTZ,
    expires_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
-- 预约队列按创建时间先来先得
CREATE INDEX reservations_queue_idx ON reservations (book_id, status, created_at);
-- 同一用户对同一本书同时只能有一个进行中的预约（排队中或待取）
CREATE UNIQUE INDEX reservations_user_book_open_unique
    ON reservations (book_id, user_id) WHERE status IN ('waiting', 'ready');

CREATE TABLE reviews (
    id         UUID PRIMARY KEY,
    book_id    UUID        NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    user_id    UUID        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    rating     SMALLINT    NOT NULL CHECK (rating BETWEEN 1 AND 5),
    content    TEXT        NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (book_id, user_id)
);
CREATE INDEX reviews_book_idx ON reviews (book_id);

CREATE TABLE audit_logs (
    id            UUID PRIMARY KEY,
    actor_id      UUID        REFERENCES users(id) ON DELETE SET NULL,
    actor_name    VARCHAR(64) NOT NULL DEFAULT '',
    action        VARCHAR(64) NOT NULL,
    resource_type VARCHAR(32) NOT NULL,
    resource_id   VARCHAR(64),
    detail        JSONB       NOT NULL DEFAULT '{}'::jsonb,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX audit_logs_created_idx ON audit_logs (created_at DESC);

CREATE TABLE daily_stats (
    stat_date             DATE PRIMARY KEY,
    loans_created         INTEGER     NOT NULL DEFAULT 0,
    loans_returned        INTEGER     NOT NULL DEFAULT 0,
    loans_overdue         INTEGER     NOT NULL DEFAULT 0,
    reservations_created  INTEGER     NOT NULL DEFAULT 0,
    new_users             INTEGER     NOT NULL DEFAULT 0,
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now()
);
