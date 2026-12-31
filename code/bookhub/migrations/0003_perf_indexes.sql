-- 第 25 章 性能优化：高频查询索引与模糊搜索 trigram 索引

-- 1) 热榜查询：按 book_id 统计近 30 天借阅次数（每本书一个相关子查询）
CREATE INDEX IF NOT EXISTS loans_book_borrowed_idx ON loans (book_id, borrowed_at DESC);

-- 2) 预约过期清理任务：只找 ready 且已过期的少量行
CREATE INDEX IF NOT EXISTS reservations_ready_expires_idx
    ON reservations (expires_at) WHERE status = 'ready';

-- 3) 审计日志按操作人 / 动作 / 资源类型筛选并按时间倒序分页
CREATE INDEX IF NOT EXISTS audit_logs_actor_idx ON audit_logs (actor_id, created_at DESC);
CREATE INDEX IF NOT EXISTS audit_logs_action_idx ON audit_logs (action, created_at DESC);
CREATE INDEX IF NOT EXISTS audit_logs_resource_type_idx
    ON audit_logs (resource_type, created_at DESC);

-- 4) 书名 / 作者 / ISBN 模糊搜索（ILIKE '%关键字%'）：btree 无法命中，使用 pg_trgm GIN 索引
CREATE EXTENSION IF NOT EXISTS pg_trgm;
CREATE INDEX IF NOT EXISTS books_title_trgm_idx ON books USING GIN (title gin_trgm_ops);
CREATE INDEX IF NOT EXISTS books_isbn_trgm_idx ON books USING GIN (COALESCE(isbn, '') gin_trgm_ops);
CREATE INDEX IF NOT EXISTS authors_name_trgm_idx ON authors USING GIN (name gin_trgm_ops);
