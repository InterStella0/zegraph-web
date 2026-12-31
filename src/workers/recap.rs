use std::sync::Arc;

use chrono::{DateTime, TimeZone, Utc};
use sqlx::types::Json;

use crate::api_models::recaps::{RecapServer, ServerRecap};
use crate::core::utils::{cached_response, get_env_bool, DAY, HOUR};
use crate::AppData;
use super::{BackgroundWorker, Query, RecapData, WorkResult, WorkerQ};

pub type RecapQuery<T> = WorkerQ<RecapData, T>;

const RECAP_YEAR: i16 = 2026;
const PREVIEW_ENV: &str = "RECAP_PREVIEW";

pub fn recap_opens() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).single().expect("a valid date")
}

pub fn recap_closes() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 8, 0, 0, 0).single().expect("a valid date")
}

fn is_shown(now: DateTime<Utc>, preview: bool) -> bool {
    preview || (recap_opens() <= now && now < recap_closes())
}

pub fn recap_is_shown() -> bool {
    is_shown(Utc::now(), get_env_bool(PREVIEW_ENV, false))
}

/// Servers with over six months between their first and last tracked session.
pub async fn recap_servers(app: &AppData) -> Result<Vec<RecapServer>, sqlx::Error> {
    cached_response("recap-2026-servers", &app.cache, DAY, || {
        sqlx::query_as!(RecapServer, r#"
            SELECT s.server_id, COALESCE(s.server_name, s.server_id) AS "server_name!", c.community_name AS "community_name?", s.readable_link
            FROM server s
            JOIN community c ON c.community_id = s.community_id
            CROSS JOIN LATERAL (
                SELECT MIN(started_at) AS first_seen, MAX(started_at) AS last_seen
                FROM player_server_session
                WHERE server_id = s.server_id
                  AND started_at < TIMESTAMPTZ '2027-01-01 00:00:00+00'
            ) tracked
            WHERE tracked.last_seen >= TIMESTAMPTZ '2026-01-01 00:00:00+00'
              AND tracked.last_seen > tracked.first_seen + INTERVAL '6 months'
            ORDER BY c.community_name, s.server_name
        "#).fetch_all(&*app.pool)
    }).await.map(|cached| cached.result)
}

pub async fn get_server_recap(app: &AppData, server_id: &str) -> WorkResult<ServerRecap> {
    let query: RecapQuery<ServerRecap> = RecapQuery::raw(Query {
        pool: app.pool.clone(),
        cache: app.cache.clone(),
        data: RecapData { server_id: server_id.to_string(), closed: recap_opens() <= Utc::now() },
    });
    BackgroundWorker::new(Arc::clone(&app.cache))
        .execute_queued(query)
        .await
        .map(|cached| cached.result)
}

worker_query! {
    /// Redis may evict its copy, so the finished recap lives in `website.server_recap` and is never
    /// recalculated. A preview, taken before the year is over, is not stored.
    RecapQuery<ServerRecap> => ServerRecap2026,
    if ctx.data.closed { 8 * DAY } else { HOUR }, Heavy,
    |self, ctx| if ctx.data.closed {
        format!("server-recap-2026:{}", ctx.data.server_id)
    } else {
        format!("server-recap-2026-preview:{}", ctx.data.server_id)
    }, {
        let server_id = &ctx.data.server_id;
        if ctx.data.closed {
            let stored = sqlx::query_scalar!(
                r#"SELECT recap AS "recap: Json<ServerRecap>" FROM website.server_recap WHERE server_id = $1 AND year = $2"#,
                server_id, RECAP_YEAR,
            ).fetch_optional(&*ctx.pool).await?;
            if let Some(Json(recap)) = stored {
                return Ok(recap);
            }
        }

        let Json(recap) = sqlx::query_file_scalar!("src/workers/sql/server_recap_2026.sql", server_id)
            .fetch_one(&*ctx.pool)
            .await?;

        if ctx.data.closed {
            sqlx::query!(
                "INSERT INTO website.server_recap (server_id, year, recap) VALUES ($1, $2, $3)
                 ON CONFLICT (server_id, year) DO NOTHING",
                server_id, RECAP_YEAR, Json(&recap) as _,
            ).execute(&*ctx.pool).await?;
        }
        Ok(recap)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{fake_cache, fake_pool, recap_data};
    use super::super::{QueryPriority, WorkerQuery};
    use super::*;

    fn query(closed: bool) -> RecapQuery<ServerRecap> {
        RecapQuery::raw(Query {
            pool: fake_pool(),
            cache: fake_cache(),
            data: RecapData { closed, ..recap_data() },
        })
    }

    #[test]
    fn it_is_shown_for_the_first_week_of_january_only() {
        let second = chrono::TimeDelta::seconds(1);
        assert!(!is_shown(recap_opens() - second, false));
        assert!(is_shown(recap_opens(), false));
        assert!(is_shown(recap_closes() - second, false));
        assert!(!is_shown(recap_closes(), false));
        assert_eq!(recap_closes() - recap_opens(), chrono::TimeDelta::days(7));
    }

    #[test]
    fn a_preview_ignores_the_window() {
        assert!(is_shown(recap_opens() - chrono::TimeDelta::days(1), true));
    }

    #[tokio::test]
    async fn a_preview_never_shares_a_key_with_the_final_recap() {
        assert_eq!(query(true).cache_key_pattern(), "server-recap-2026:server-1");
        assert_eq!(query(false).cache_key_pattern(), "server-recap-2026-preview:server-1");
    }

    #[tokio::test]
    async fn the_final_recap_stays_cached_for_the_whole_window() {
        let window = (recap_closes() - recap_opens()).num_seconds() as u64;
        assert!(query(true).ttl() > window);
        assert_eq!(query(false).ttl(), HOUR);
        assert!(matches!(query(true).priority(), QueryPriority::Heavy));
    }

    #[test]
    fn the_sql_is_pinned_to_one_server_and_2026() {
        let sql = include_str!("sql/server_recap_2026.sql");
        assert!(sql.contains("TIMESTAMPTZ '2026-01-01 00:00:00+00' AS year_start"));
        assert!(sql.contains("TIMESTAMPTZ '2027-01-01 00:00:00+00' AS year_end"));
        for table in ["FROM server_map_played smp", "FROM player_server_session pss"] {
            for (at, _) in sql.match_indices(table) {
                let scope = &sql[at..sql.len().min(at + 220)];
                assert!(scope.contains("server_id = $1"), "unscoped read: {scope}");
            }
        }
    }
}
