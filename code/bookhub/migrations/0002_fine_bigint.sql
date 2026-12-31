-- 罚金以「分」为单位，金额列统一使用 BIGINT，避免与 Rust 的 i64 不一致或远期为金额换算引入溢出风险
ALTER TABLE loans ALTER COLUMN overdue_fine_cents TYPE BIGINT;
