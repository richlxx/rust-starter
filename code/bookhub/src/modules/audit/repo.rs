use sqlx::postgres::Postgres;
use sqlx::types::Json;
use sqlx::{PgPool, QueryBuilder};
use uuid::Uuid;

use crate::pagination::PageResponse;

use super::model::{AuditLog, NewAuditLog};

pub struct AuditFilter<'a> {
    pub actor_id: Option<Uuid>,
    pub action: Option<&'a str>,
    pub resource_type: Option<&'a str>,
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, filter: &AuditFilter<'_>) {
    qb.push(" WHERE 1 = 1");
    if let Some(actor_id) = filter.actor_id {
        qb.push(" AND actor_id = ").push_bind(actor_id);
    }
    if let Some(action) = filter.action {
        qb.push(" AND action = ").push_bind(action);
    }
    if let Some(resource_type) = filter.resource_type {
        qb.push(" AND resource_type = ").push_bind(resource_type);
    }
}

pub async fn insert(pool: &PgPool, entry: &NewAuditLog) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO audit_logs (id, actor_id, actor_name, action, resource_type, resource_id, detail) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(Uuid::now_v7())
    .bind(entry.actor_id)
    .bind(&entry.actor_name)
    .bind(&entry.action)
    .bind(&entry.resource_type)
    .bind(&entry.resource_id)
    .bind(Json(&entry.detail))
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list(
    pool: &PgPool,
    filter: &AuditFilter<'_>,
    page: u32,
    page_size: u32,
) -> Result<PageResponse<AuditLog>, sqlx::Error> {
    let mut count_qb: QueryBuilder<Postgres> = QueryBuilder::new("SELECT count(*) FROM audit_logs");
    push_filters(&mut count_qb, filter);
    let total: i64 = count_qb.build_query_scalar().fetch_one(pool).await?;

    let mut list_qb: QueryBuilder<Postgres> = QueryBuilder::new(
        "SELECT id, actor_id, actor_name, action, resource_type, resource_id, detail, created_at \
         FROM audit_logs",
    );
    push_filters(&mut list_qb, filter);
    list_qb.push(" ORDER BY created_at DESC, id DESC");
    list_qb.push(" LIMIT ").push_bind(i64::from(page_size));
    list_qb
        .push(" OFFSET ")
        .push_bind(i64::from(page - 1) * i64::from(page_size));

    let items: Vec<AuditLog> = list_qb.build_query_as().fetch_all(pool).await?;
    Ok(PageResponse {
        items,
        total,
        page,
        page_size,
    })
}
