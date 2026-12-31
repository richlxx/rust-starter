use chrono::Utc;

use crate::error::AppError;
use crate::state::AppState;

use super::dto::StatsOverviewResponse;
use super::repo;

const RECENT_DAYS: i64 = 7;

pub async fn overview(state: &AppState) -> Result<StatsOverviewResponse, AppError> {
    let realtime = repo::realtime(&state.db).await?;
    let daily = repo::list_recent(&state.db, RECENT_DAYS)
        .await?
        .into_iter()
        .map(Into::into)
        .collect();
    Ok(StatsOverviewResponse {
        generated_at: Utc::now(),
        realtime,
        daily,
    })
}
