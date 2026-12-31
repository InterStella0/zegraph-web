use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use chrono::{DateTime, Utc};
use sqlx::{Pool, Postgres};
use sqlx::postgres::PgQueryResult;
use sqlx::postgres::types::PgInterval;
use sqlx::types::time::OffsetDateTime;
use crate::api_models::players::*;
use crate::api_models::maps::*;
use crate::core::utils::*;
use crate::routers::players::{get_player, get_player_cache_key, PLAYER_DEFAULT_KEY};
use crate::FastCache;
use crate::models::admins::{DbGlobalRefreshTarget, DbGlobalSums, DbPlayerGlobalPlaytime};
use crate::models::maps::*;
use crate::models::players::*;
use crate::core::period::TimePeriod;
use super::{BackgroundWorker, Cacheable, JobKind, PlayerContext, PlayerData, PlayerGlobalData, PlayerPeriodData, PlayerSessionData, Query, QueryPriority, RefreshJob, WorkError, WorkResult, WorkerQ, WorkerQuery};

struct DbMightFriendsCalculated{
    last_calculated: String,
    ended_at: Option<OffsetDateTime>,
}

#[allow(dead_code)]
struct DbWorkerLastCalculated{
    player_id: String,
    server_id: String,
    worker_type: String,
    last_calculated: String,
}

pub type PlayerSessionQuery<T> = WorkerQ<PlayerSessionData, T>;
pub type PlayerBasicQuery<T> = WorkerQ<PlayerData, T>;
pub type PlayerGlobalQuery<T> = WorkerQ<PlayerGlobalData, T>;
pub type PlayerPeriodQuery<T> = WorkerQ<PlayerPeriodData, T>;

impl<T> PlayerSessionQuery<T> {
    fn new(ctx: &PlayerContext, pool: Arc<Pool<Postgres>>, cache: Arc<FastCache>, session_id: &str) -> Self {
        Self::raw(Query { pool, cache, data: PlayerSessionData {
            player_id: ctx.player.player_id.clone(),
            server_id: ctx.server.server_id.clone(),
            session_id: session_id.to_string(),
        }})
    }
}
impl<T> PlayerBasicQuery<T> {
    fn new(ctx: &PlayerContext, pool: Arc<Pool<Postgres>>, cache: Arc<FastCache>) -> Self {
        Self::raw(Query { pool, cache, data: PlayerData {
            player_id: ctx.player.player_id.clone(),
            server_id: ctx.server.server_id.clone(),
            current_session: ctx.cache_key.current.clone()
        }})
    }
}
impl<T> PlayerGlobalQuery<T> {
    fn new(canonical_id: &str, pool: Arc<Pool<Postgres>>, cache: Arc<FastCache>) -> Self {
        Self::raw(Query { pool, cache, data: PlayerGlobalData { canonical_id: canonical_id.to_string() } })
    }
}
impl<T> PlayerPeriodQuery<T> {
    fn new(ctx: &PlayerContext, period: TimePeriod, pool: Arc<Pool<Postgres>>, cache: Arc<FastCache>) -> Self {
        Self::raw(Query { pool, cache, data: ctx.period_data(period) })
    }
}

worker_query! {
    PlayerBasicQuery<Vec<DbPlayerSessionTime>> => PlayerSessionTime, 60 * DAY, Light,
    |self, ctx| format!("player-session-v2:{}:{}:{{session}}", ctx.data.server_id, ctx.data.player_id), {
        sqlx::query_as!(DbPlayerSessionTime, "
            SELECT
                d.day AS bucket_time,
                ROUND((
                    SUM(EXTRACT(EPOCH FROM (LEAST(ended_at, d.day + INTERVAL '24 hours') - GREATEST(started_at, d.day)))) / 3600
                )::numeric, 2)::double precision AS hour_duration
            FROM public.player_server_session
            CROSS JOIN LATERAL generate_series(
                DATE_TRUNC('day', started_at AT TIME ZONE 'UTC'),
                DATE_TRUNC('day', ended_at AT TIME ZONE 'UTC'),
                INTERVAL '1 day'
            ) AS g(utc_day)
            CROSS JOIN LATERAL (SELECT g.utc_day AT TIME ZONE 'UTC' AS day) d
            WHERE player_id = $1 AND server_id = $2
              AND ended_at > d.day
            GROUP BY bucket_time
            ORDER BY bucket_time;
        ", ctx.data.player_id, ctx.data.server_id).fetch_all(&*ctx.pool).await
    }
}

async fn calculate_db_player_map(ctx: &Query<PlayerData>, worker_type: &str) -> Result<(), sqlx::Error> {
    let worker_data = get_worker_player_key(ctx, worker_type).await?;
    let has_no_completed_session = worker_data.start.is_none();
    let save_result;
    let mut plays = vec![];
    if let Some(start_session) = worker_data.start {
        if worker_data.no_data || start_session != worker_data.end{
            plays = sqlx::query_as!(DbPlayerMapPlayed, "
                 WITH vars AS (
                    SELECT $3::text::uuid AS session_target_id,
                           $4::text::uuid AS session_end_id
                ),
                time_bounds AS (
                    SELECT
                        (SELECT CASE WHEN $5 THEN started_at ELSE ended_at END FROM player_server_session
                         WHERE server_id = $2
                           AND player_id = $1
                           AND session_id = v.session_target_id) AS start_time,
                        (SELECT started_at FROM player_server_session
                         WHERE server_id = $2
                           AND player_id = $1
                           AND session_id = v.session_end_id) AS end_time
                    FROM vars v
                )
                SELECT
                    sm.server_id,
                    sm.map,
                    SUM(LEAST(pss.ended_at, sm.ended_at) - GREATEST(pss.started_at, sm.started_at)) AS played
                FROM server_map_played sm
                LEFT JOIN server_map mp ON sm.map = mp.map AND sm.server_id = mp.server_id
                JOIN player_server_session pss ON pss.server_id = sm.server_id
                    AND pss.player_id = $1
                    AND pss.ended_at IS NOT NULL
                    AND tstzrange(sm.started_at, sm.ended_at) && tstzrange(pss.started_at, pss.ended_at)
                    AND pss.started_at BETWEEN (SELECT start_time FROM time_bounds)
                                           AND (SELECT end_time FROM time_bounds)
                WHERE sm.server_id = $2
                GROUP BY sm.server_id, sm.map
                ORDER BY played DESC;
            ", ctx.data.player_id, ctx.data.server_id, start_session, worker_data.end, worker_data.no_data).fetch_all(&*ctx.pool).await?;
        }
        save_result = true;
    }else{
        plays = sqlx::query_as!(DbPlayerMapPlayed, "
                 WITH time_bounds AS (
                    SELECT
                        (SELECT started_at FROM player_server_session
                         WHERE server_id = $2
                           AND player_id = $1
                         LIMIT 1) AS start_time,
                        CURRENT_TIMESTAMP AS end_time
                )
                SELECT
                    sm.server_id,
                    sm.map,
                    SUM(LEAST((SELECT end_time FROM time_bounds), sm.ended_at) - GREATEST(pss.started_at, sm.started_at)) AS played
                FROM server_map_played sm
                LEFT JOIN server_map mp ON sm.map = mp.map AND sm.server_id = mp.server_id
                JOIN player_server_session pss ON pss.server_id = sm.server_id
                    AND pss.player_id = $1
                    AND tstzrange(sm.started_at, sm.ended_at) && tstzrange((SELECT start_time FROM time_bounds), (SELECT end_time FROM time_bounds))
                WHERE sm.server_id = $2
                GROUP BY sm.server_id, sm.map
                ORDER BY played DESC;
            ", ctx.data.player_id, ctx.data.server_id).fetch_all(&*ctx.pool).await?;
        save_result = false;
    }
    let mut server_ids = vec![];
    let mut player_ids = vec![];
    let mut maps = vec![];
    let mut played = vec![];
    for row in plays{
        server_ids.push(ctx.data.server_id.clone());
        player_ids.push(ctx.data.player_id.clone());
        maps.push(row.map.unwrap_or_default());
        played.push(row.played.unwrap_or_default());
    }

    if worker_data.no_data || has_no_completed_session {
        let _ = sqlx::query!("
                    INSERT INTO website.player_map_time(player_id, server_id, map, total_playtime)
                    SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::INTERVAL[])
                    ON CONFLICT(player_id, server_id, map)
                    DO UPDATE SET
                        total_playtime = EXCLUDED.total_playtime
                ", &player_ids[..],
                    &server_ids[..],
                    &maps[..],
                    &played[..])
            .execute(&*ctx.pool).await?;
    } else {
        let _ = sqlx::query!("
                    INSERT INTO website.player_map_time(player_id, server_id, map, total_playtime)
                    SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::INTERVAL[])
                    ON CONFLICT(player_id, server_id, map)
                    DO UPDATE SET
                        total_playtime = website.player_map_time.total_playtime + EXCLUDED.total_playtime
                ", &player_ids[..],
                    &server_ids[..],
                    &maps[..],
                    &played[..])
            .execute(&*ctx.pool).await?;
    }

    if save_result{
        let _ = update_worker_time(ctx, worker_type, &worker_data.end).await?;
    }
    Ok(())
}


worker_query! {
    PlayerBasicQuery<Vec<DbPlayerMapPlayed>> => PlayerMapPlayed, 60 * DAY, Heavy,
    |self, ctx| format!("player-map-played:{}:{}:{{session}}", ctx.data.server_id, ctx.data.player_id), {
        let redis_pool = ctx.cache.redis_pool.clone();
        let worker_type = "playermap";
        let lock_key = format!("lock:player_map_time:{}:{}", ctx.data.server_id, ctx.data.player_id);

        if let Some(lock_id) = try_redis_lock(&redis_pool, &lock_key, 60 * 5).await {
            tracing::info!("LOCK ACQUIRED {}", &lock_key);

            let result = calculate_db_player_map(ctx, worker_type).await;

            release_redis_lock(&redis_pool, &lock_key, &lock_id).await;
            tracing::info!("LOCK RELEASED {}", &lock_key);

            result?;
        } else {
            tracing::warn!("SKIPPING RECALCULATION, LOCK HELD {}", &lock_key);
        }
        sqlx::query_as!(DbPlayerMapPlayed, "
            SELECT server_id, map, total_playtime AS played
            FROM website.player_map_time
            WHERE player_id = $1 AND server_id = $2
            ORDER BY total_playtime DESC
        ", ctx.data.player_id, ctx.data.server_id).fetch_all(&*ctx.pool).await
    }
}
worker_query! {
    PlayerBasicQuery<Option<DbPlayerRank>> => PlayerPlaytimeRanks, HOUR, Light,
    |self, ctx| format!("player-play-ranks:{}:{}:{{session}}", ctx.data.server_id, ctx.data.player_id), {
        sqlx::query_as!(DbPlayerRank, "
            SELECT gp.global_rank AS \"global_playtime?\",
                ppr.playtime_rank AS total_playtime,
                ppr.casual_rank AS casual_playtime,
                ppr.tryhard_rank AS tryhard_playtime,
                ppr.mixed_rank AS mixed_playtime
            FROM website.player_playtime_ranks ppr
            JOIN player p ON p.player_id = ppr.player_id
            LEFT JOIN website.player_global_playtime gp
                ON gp.player_id = COALESCE(p.associated_player_id, p.player_id)
                    AND gp.player_id ~ '^[0-9]+$'
            WHERE ppr.server_id=$1 AND ppr.player_id=$2
        ", self.context.data.server_id, self.context.data.player_id)
            .fetch_optional(&*self.context.pool.clone()).await
    }
}
worker_query! {
    PlayerBasicQuery<Vec<DbMapRank>> => PlayerMapRanks, HOUR, Light,
    |self, ctx| format!("player-map-ranks-v2:{}:{}:{{session}}", ctx.data.server_id, ctx.data.player_id), {
        sqlx::query_as!(DbMapRank, "
            WITH map_ranks AS MATERIALIZED (
                SELECT c.player_id, c.map,
                    RANK() OVER (PARTITION BY c.map ORDER BY c.total_playtime DESC) AS rank,
                    COUNT(*) OVER (PARTITION BY c.map) AS players
                FROM website.player_map_time c
                WHERE c.server_id=$1 AND c.total_playtime > make_interval(hours => $3)
                    AND NOT EXISTS (SELECT 1 FROM bot_player b WHERE b.player_id = c.player_id)
            )
            SELECT pmr.map, pmr.map_rank AS rank, pmt.total_playtime,
                mr.rank AS qualified_rank, mr.rank::float8 / mr.players AS score
            FROM website.player_map_rank pmr
            JOIN website.player_map_time pmt
                ON pmt.player_id = pmr.player_id
                    AND pmt.map = pmr.map
                    AND pmt.server_id = pmr.server_id
            LEFT JOIN map_ranks mr ON mr.map = pmr.map AND mr.player_id = pmr.player_id
            WHERE pmr.server_id=$1 AND pmr.player_id=$2
            ORDER BY pmr.map_rank, pmt.total_playtime DESC
        ", self.context.data.server_id, self.context.data.player_id, BEST_MAP_RANK_MIN_HOURS)
            .fetch_all(&*self.context.pool.clone()).await
    }
}
worker_query! {
    PlayerBasicQuery<Vec<DbPlayerAlias>> => PlayerAliases, 60 * DAY, Light,
    |self, ctx| format!("player-aliases:{}:{{session}}", ctx.data.player_id), {
        sqlx::query_as!(DbPlayerAlias, "
            SELECT event_value as name, created_at FROM player_activity
            WHERE event_name='name' AND player_id=$1
            ORDER BY created_at
        ", ctx.data.player_id).fetch_all(&*ctx.pool).await
    }
}
worker_query! {
    PlayerBasicQuery<Option<DbGflPlayerStats>> => PlayerLegacyStats, 120 * DAY, Light,
    |self, ctx| format!("player-gfl-stats:{}:{}:stats", ctx.data.server_id, ctx.data.player_id), {
        sqlx::query_as!(DbGflPlayerStats, "
            SELECT
              steamid64,
              points,
              human_time,
              zombie_time,
              zombie_killed,
              headshot,
              infected_time,
              item_usage,
              boss_killed,
              leader_count,
              td_count,
              NULLIF(personaname, '') AS personaname,
              timestamp AT TIME ZONE 'UTC' AS last_seen,
              rank_total_playtime,
              rank_zombie_time,
              rank_points,
              rank_human_time,
              rank_zombie_killed,
              rank_headshot,
              rank_infected_time,
              rank_item_usage,
              rank_boss_killed,
              rank_leader_count,
              rank_td_count
            FROM external_data.gfl_csgo_players
            WHERE steamid64 = (
                SELECT COALESCE(associated_player_id, player_id) FROM player WHERE player_id = $1
            )
        ", self.context.data.player_id).fetch_optional(&*self.context.pool).await
    }
}
worker_query! {
    PlayerBasicQuery<Option<DbNidePlayerStats>> => PlayerNideStats, HOUR, Light,
    |self, ctx| format!("player-nide-stats:{}:{}:stats", ctx.data.server_id, ctx.data.player_id), {
        sqlx::query_as!(DbNidePlayerStats, "
            SELECT name, points, rank, kills, deaths, kills_per_death, kills_per_minute, headshots,
                   headshots_per_kill, shots_per_kill, weapon_accuracy, longest_kill_streak,
                   longest_death_streak, total_connection_time::BIGINT AS playtime, country,
                   country_code, updated_at
            FROM external_data.nide_players
            WHERE steam_id = $1
            ORDER BY updated_at DESC NULLS LAST
            LIMIT 1
        ", ctx.data.player_id).fetch_optional(&*ctx.pool).await
    }
}
worker_query! {
    PlayerBasicQuery<Option<DbMapeadoresPlayerStats>> => PlayerMapeadoresStats, HOUR, Light,
    |self, ctx| format!("player-mapeadores-stats:{}:{}:stats", ctx.data.server_id, ctx.data.player_id), {
        sqlx::query_as!(DbMapeadoresPlayerStats, r#"
            SELECT name, minutes::BIGINT * 60 AS "playtime!", position, is_supporter, fetched_at
            FROM external_data.mapeadores_playtime
            WHERE steamid64 = $1
        "#, ctx.data.player_id).fetch_optional(&*ctx.pool).await
    }
}
worker_query! {
    PlayerBasicQuery<Option<DbRunawayPlayerStats>> => PlayerRunawayStats, HOUR, Light,
    |self, ctx| format!("player-runaway-stats:{}:{}:stats", ctx.data.server_id, ctx.data.player_id), {
        // Unresolved names are tracked under made-up ids; one later linked to a steam64 reads that row.
        sqlx::query_as!(DbRunawayPlayerStats, "
            SELECT points, total_points, fetched_at
            FROM external_data.runaway_points
            WHERE steamid64 = (
                SELECT COALESCE(associated_player_id, player_id) FROM player WHERE player_id = $1
            )
        ", ctx.data.player_id).fetch_optional(&*ctx.pool).await
    }
}
worker_query! {
    PlayerBasicQuery<Option<DbSkialPlayerStats>> => PlayerSkialStats, HOUR, Light,
    |self, ctx| format!("player-skial-stats:{}:{}:stats", ctx.data.server_id, ctx.data.player_id), {
        sqlx::query_as!(DbSkialPlayerStats, r#"
            SELECT name, playtime::BIGINT AS "playtime!", afk_time::BIGINT AS "afk_time!",
                   season_playtime::BIGINT AS "season_playtime!", na_share::FLOAT8 AS "na_share!",
                   last_seen, fetched_at
            FROM external_data.skial_ze_playtime
            WHERE steamid64 = (
                SELECT COALESCE(associated_player_id, player_id) FROM player WHERE player_id = $1
            )
        "#, ctx.data.player_id).fetch_optional(&*ctx.pool).await
    }
}
struct DbServerMapState{
    #[allow(dead_code)]
    server_id: String,
    sum_key: Option<String>,
}


async fn update_worker_time(context: &Query<PlayerData>, worker_type: &str, end_calculation: &str) -> Result<PgQueryResult, sqlx::Error>{
    sqlx::query!("
            INSERT INTO website.player_server_worker(player_id, server_id, type, last_calculated)
            VALUES ($1, $2, $3, $4::text::uuid)
            ON CONFLICT(player_id, server_id, type)
            DO UPDATE SET last_calculated = EXCLUDED.last_calculated
        ", context.data.player_id, context.data.server_id, worker_type, end_calculation)
        .execute(&*context.pool).await
}


#[derive(Debug, Default, PartialEq)]
struct PlaytimeSplit {
    total: Duration,
    casual: Duration,
    tryhard: Duration,
    mixed: Duration,
}

impl PlaytimeSplit {
    fn category(&self) -> Option<String> {
        if self.total < Duration::from_secs(5 * 60 * 60) {
            return None;
        }
        let total = self.total.as_secs_f64();
        let share = |part: Duration| part.as_secs_f64() / total;
        if share(self.casual) >= 0.6 {
            Some("casual".to_string())
        } else if share(self.tryhard) >= 0.6 {
            Some("tryhard".to_string())
        } else if share(self.mixed) >= 0.6 {
            Some("mixed".to_string())
        } else {
            None
        }
    }
}

async fn fetch_map_infos(pool: &Pool<Postgres>, server_id: &str) -> Result<HashMap<String, DbMapBriefInfo>, sqlx::Error> {
    let map_infos = sqlx::query_as!(DbMapBriefInfo, "
        SELECT
            sm.map as name,
            COALESCE(sm.is_tryhard, mam.is_tryhard) as is_tryhard,
            COALESCE(sm.is_casual, mam.is_casual) as is_casual,
            sm.first_occurrence
        FROM server_map sm
        LEFT JOIN map_metadata mam ON mam.name = sm.map
        WHERE sm.server_id=$1
        ", server_id).fetch_all(pool).await?;

    Ok(map_infos
        .into_iter()
        .map(|info| (info.name.clone(), info))
        .collect())
}

fn split_playtime(maps: &[DbPlayerMapPlayed], infos: &HashMap<String, DbMapBriefInfo>) -> PlaytimeSplit {
    let mut split = PlaytimeSplit::default();
    for played in maps {
        let duration = played.played.map(interval_to_duration).unwrap_or(Duration::ZERO);
        split.total += duration;
        let Some(info) = played.map.as_ref().and_then(|map| infos.get(map)) else {
            continue;
        };
        let is_casual = info.is_casual.unwrap_or_default();
        let is_tryhard = info.is_tryhard.unwrap_or_default();
        if is_casual && is_tryhard {
            split.mixed += duration;
        } else if is_casual {
            split.casual += duration;
        } else if is_tryhard {
            split.tryhard += duration;
        }
    }
    split
}

worker_query! {
    PlayerBasicQuery<DbPlayerDetail> => PlayerDetail, 60 * DAY, Heavy,
    |self, ctx| format!("player_detail:{}:{}:{{session}}", ctx.data.server_id, ctx.data.player_id), {
        let map_state = sqlx::query_as!(DbServerMapState, "
            SELECT
              sm.server_id,
                  STRING_AGG(
                    sm.map || ':' ||
                    COALESCE(CAST(COALESCE(sm.is_tryhard, mam.is_tryhard) AS INT), -1) || ':' ||
                    COALESCE(CAST(COALESCE(sm.is_casual, mam.is_casual) AS INT), -1),
                    '|' ORDER BY sm.map
                ) AS sum_key
            FROM server_map sm
            LEFT JOIN map_metadata mam ON mam.name = sm.map
            WHERE sm.server_id = $1
            GROUP BY sm.server_id
        ", ctx.data.server_id).fetch_one(&*ctx.pool).await?;

        let sum_key =  map_state.sum_key.unwrap_or_default();

        let worker_type = "player_playtime";
        let worker_data = get_worker_player_key(ctx, worker_type).await?;
        let has_no_completed_session = worker_data.start.is_none();

        let query: PlayerBasicQuery<Vec<DbPlayerMapPlayed>> = PlayerBasicQuery::raw(self.context.clone());
        let maps = query.execute().await?;

        let infos = fetch_map_infos(&ctx.pool, &ctx.data.server_id).await?;
        let PlaytimeSplit { total, casual, tryhard, mixed } = split_playtime(&maps, &infos);
        let total_playtime: PgInterval = total.try_into().unwrap_or_default();
        let casual_playtime: PgInterval = casual.try_into().unwrap_or_default();
        let tryhard_playtime: PgInterval = tryhard.try_into().unwrap_or_default();
        let mixed_playtime: PgInterval = mixed.try_into().unwrap_or_default();
        sqlx::query!("
            WITH pre_var AS (
                SELECT $3::INTERVAL AS total,
                $4::INTERVAL AS casual,
                $5::INTERVAL AS tryhard,
                $6::INTERVAL AS mixed,
                COALESCE((
                    SELECT playtime_correction
                    FROM website.player_external_playtime
                    WHERE player_id = $1 AND server_id = $2
                ), INTERVAL '0') AS correction
            ),
            category_calc AS (
                SELECT
                    CASE
                        WHEN pre_var.total < INTERVAL '5 hours' THEN null
                        WHEN EXTRACT(EPOCH FROM pre_var.casual) / NULLIF(EXTRACT(EPOCH FROM pre_var.total), 1) >= 0.6 THEN 'casual'
                        WHEN EXTRACT(EPOCH FROM pre_var.tryhard) / NULLIF(EXTRACT(EPOCH FROM pre_var.total), 1) >= 0.6 THEN 'tryhard'
                        WHEN EXTRACT(EPOCH FROM pre_var.mixed) / NULLIF(EXTRACT(EPOCH FROM pre_var.total), 1) >= 0.6 THEN 'mixed'
                        ELSE null
                    END AS category
                FROM pre_var
            )
            INSERT INTO website.player_playtime(
                player_id, server_id, total_playtime, tracked_playtime, casual_playtime, tryhard_playtime,
                mixed_playtime, playtime_correction, sum_key, category
            )
            SELECT
                $1, $2, GREATEST(v.total + v.correction, INTERVAL '0'), v.total, $4, $5, $6, v.correction, $7, c.category
            FROM category_calc AS c, pre_var AS v
            ON CONFLICT (player_id, server_id)
            DO UPDATE
            SET
                total_playtime = EXCLUDED.total_playtime,
                tracked_playtime = EXCLUDED.tracked_playtime,
                casual_playtime = EXCLUDED.casual_playtime,
                tryhard_playtime = EXCLUDED.tryhard_playtime,
                mixed_playtime = EXCLUDED.mixed_playtime,
                playtime_correction = EXCLUDED.playtime_correction,
                category = EXCLUDED.category,
                sum_key = EXCLUDED.sum_key;
        ", ctx.data.player_id, ctx.data.server_id, total_playtime,
            casual_playtime, tryhard_playtime, mixed_playtime, sum_key
        ).execute(&*ctx.pool).await?;

        if !has_no_completed_session{
            let _ = update_worker_time(ctx, worker_type, &worker_data.end).await?;
        }

        sqlx::query_as!(DbPlayerDetail, "
            SELECT
                su.player_id,
                su.player_name,
                su.created_at,
                su.associated_player_id,
                $3::INTERVAL AS total_playtime, pp.casual_playtime, pp.tryhard_playtime, pp.mixed_playtime,
                0::int AS rank,
                pp.category,
                NULL::TIMESTAMPTZ AS online_since,
                NULL::TIMESTAMPTZ AS last_played,
                NULL::TIMESTAMPTZ AS last_played_ended,
                NULL::interval AS last_played_duration
            FROM player su
            JOIN website.player_playtime pp on pp.player_id = su.player_id
            WHERE pp.server_id=$2 AND pp.player_id=$1
            LIMIT 1
        ", ctx.data.player_id, ctx.data.server_id, total_playtime).fetch_one(&*ctx.pool).await
    }
}
worker_query! {
    PlayerBasicQuery<Vec<DbPlayerRegionTime>> => PlayerRegionTime, 60 * DAY, Light,
    |self, ctx| format!("player-region:{}:{}:{{session}}", ctx.data.server_id, ctx.data.player_id), {
        sqlx::query_as!(DbPlayerRegionTime, "
            WITH session_days AS (
                SELECT
                    s.session_id,
                    generate_series(
                    date_trunc('day', s.started_at),
                    date_trunc('day', s.ended_at),
                    interval '1 day'
                    ) AS session_day,
                    s.started_at,
                    s.ended_at
                FROM player_server_session s
                WHERE player_id = $1 AND server_id=$2
            ),
            region_intervals AS (
                SELECT
                    sd.session_id,
                    rt.region_id,
                    s.region_start,
                    s.region_end,
                    sd.started_at,
                    sd.ended_at
                FROM session_days sd
                CROSS JOIN region_time rt
                CROSS JOIN LATERAL (
                    VALUES
                        (
                            ((sd.session_day::date || ' ' || rt.start_time::text)::timestamptz),
                            CASE
                                WHEN rt.start_time < rt.end_time THEN
                                    ((sd.session_day::date || ' ' || rt.end_time::text)::timestamptz)
                                ELSE
                                    (((sd.session_day::date + 1)::date || ' 00:00:00' || right(rt.end_time::text, length(rt.end_time::text) - 8))::timestamptz)
                            END
                        ),
                        (
                            ((sd.session_day::date || ' 00:00:00' || right(rt.end_time::text, length(rt.end_time::text) - 8))::timestamptz),
                            CASE
                                WHEN rt.start_time < rt.end_time THEN
                                    NULL
                                ELSE
                                    ((sd.session_day::date || ' ' || rt.end_time::text)::timestamptz)
                            END
                        )
                ) AS s(region_start, region_end)
                WHERE s.region_end IS NOT NULL
            ),
            session_region_overlap AS (
                SELECT
                    session_id,
                    region_id,
                    GREATEST(region_start, started_at) AS overlap_start,
                    LEAST(region_end, ended_at) AS overlap_end
                FROM region_intervals
                WHERE LEAST(region_end, ended_at) > GREATEST(region_start, started_at)
            ), finished AS (
                SELECT
                region_id,
                sum(overlap_end - overlap_start) AS played_time
                FROM session_region_overlap
                GROUP BY region_id
            )
            SELECT *,
                (SELECT region_name FROM region_time WHERE region_id=o.region_id LIMIT 1) AS region_name
            FROM finished o
            ORDER BY o.played_time
        ", ctx.data.player_id, ctx.data.server_id)
            .fetch_all(&*ctx.pool).await
    }
}

struct LastWorkerCalculate{
    start: Option<String>,
    end: String,
    no_data: bool,
}
async fn get_worker_player_key(ctx: &Query<PlayerData>, worker_type: &str) -> Result<LastWorkerCalculate, sqlx::Error> {
    let player_id = &ctx.data.player_id;
    let server_id = &ctx.data.server_id;
    let last_calculated_row = sqlx::query_as!(DbWorkerLastCalculated, "
            SELECT player_id, server_id, type worker_type, last_calculated
            FROM website.player_server_worker
            WHERE player_id=$1 AND server_id=$2 AND type=$3
            LIMIT 1
        ", player_id, server_id, worker_type)
        .fetch_optional(&*ctx.pool).await?;

    let has_data = last_calculated_row.is_some();
    let (start, end) = match last_calculated_row {
        Some(last_calculated) => (Some(last_calculated.last_calculated), ctx.data.current_session.clone()),
        None => {
            if let Some(start) = sqlx::query_as!(DbPlayerSession, "
                    SELECT session_id, player_id, server_id, started_at, ended_at, last_verified, COALESCE(false, NULL) AS is_anonymous
                    FROM player_server_session
                    WHERE server_id = $1
                      AND player_id = $2
                      AND ended_at IS NOT NULL
                    ORDER BY started_at
                    LIMIT 1
                ", ctx.data.server_id, ctx.data.player_id).fetch_optional(&*ctx.pool).await?{
                (Some(start.session_id), ctx.data.current_session.clone())
            }else {
                (None, ctx.data.current_session.clone())
            }
        }
    };
    Ok(LastWorkerCalculate { start, end, no_data: !has_data })
}



worker_query! {
    PlayerSessionQuery<Vec<DbPlayerSeen>> => PlayerSeen, 7 * DAY, Heavy,
    |self, ctx| format!("player-seen-session:{}:{}:{}", ctx.data.server_id, ctx.data.player_id, ctx.data.session_id), {
        sqlx::query_as!(DbPlayerSeen, "
            WITH overlapping AS (
              SELECT
                target_session.player_id,
                s2.player_id AS seen_player,
                LEAST(target_session.ended_at, COALESCE(s2.ended_at, target_session.ended_at)) - GREATEST(target_session.started_at, s2.started_at) AS overlap_duration,
                LEAST(target_session.ended_at, COALESCE(s2.ended_at, target_session.ended_at)) AS seen_on
            FROM (
              SELECT player_id, server_id, started_at, COALESCE(ended_at, current_timestamp) ended_at
              FROM player_server_session
              WHERE session_id = ($3::TEXT::uuid) AND server_id=$1 AND player_id=$2
              LIMIT 1
            ) AS target_session
            JOIN player_server_session s2
              ON s2.server_id = target_session.server_id
             AND s2.player_id <> target_session.player_id
             AND tstzrange(s2.started_at, s2.ended_at)
                 && tstzrange(target_session.started_at, target_session.ended_at)
            )
            SELECT
              o.seen_player AS player_id,
              p.player_name,
              SUM(o.overlap_duration) AS total_time_together,
              MAX(o.seen_on) AS last_seen
            FROM overlapping o
            JOIN player p ON p.player_id = o.seen_player
            GROUP BY o.seen_player, p.player_name
            ORDER BY total_time_together DESC
        ", ctx.data.server_id, ctx.data.player_id, ctx.data.session_id).fetch_all(&*ctx.pool).await
    }
}

pub const MIGHT_FRIENDS_LIMIT: i64 = 100;
const PLAYED_WITH_PAGE_SIZE: i64 = 20;
pub const MIGHT_FRIENDS_WORKER: &str = "might_friends";
const LIVE_SEARCH_MIN_CHARS: usize = 3;

fn escape_like(value: &str) -> String {
    value.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

worker_query! {
    PlayerBasicQuery<Vec<DbPlayerSeen>> => PlayerMightFriends, DAY, Heavy,
    |self, ctx| format!("player-might-friends:{}:{}:{{session}}", ctx.data.server_id, ctx.data.player_id), {
        if ctx.data.current_session == PLAYER_DEFAULT_KEY {
            return Ok(vec![]);
        }

        let mut tx = ctx.pool.begin().await?;
        sqlx::query("SET LOCAL jit = off").execute(&mut *tx).await?;
        sqlx::query("SET LOCAL statement_timeout = '60s'").execute(&mut *tx).await?;

        let friends = sqlx::query_as!(DbPlayerSeen, "
            WITH target AS NOT MATERIALIZED (
                SELECT started_at, ended_at
                FROM player_server_session
                WHERE server_id = $1 AND player_id = $2 AND ended_at IS NOT NULL
            ),
            pairs AS (
                SELECT s2.player_id, t.started_at AS ts, t.ended_at AS te, s2.started_at AS ss, s2.ended_at AS se
                FROM target t
                JOIN player_server_session s2
                  ON s2.server_id = $1
                 AND s2.started_at >= t.started_at - INTERVAL '1 day'
                 AND s2.started_at < t.ended_at
                 AND s2.ended_at > t.started_at
                 AND s2.player_id <> $2
                 AND NOT EXISTS (SELECT 1 FROM bot_player b WHERE b.player_id = s2.player_id)
                UNION ALL
                SELECT s2.player_id, t.started_at, t.ended_at, s2.started_at, t.ended_at
                FROM target t
                JOIN player_server_session s2
                  ON s2.server_id = $1
                 AND s2.ended_at IS NULL
                 AND s2.started_at >= t.started_at - INTERVAL '1 day'
                 AND s2.started_at < t.ended_at
                 AND s2.player_id <> $2
                 AND NOT EXISTS (SELECT 1 FROM bot_player b WHERE b.player_id = s2.player_id)
            ),
            ranked AS (
                SELECT
                    player_id AS meet_player_id,
                    SUM(LEAST(te, se) - GREATEST(ts, ss)) AS total_time_together,
                    MAX(LEAST(te, se)) AS last_seen
                FROM pairs
                GROUP BY player_id
                ORDER BY total_time_together DESC, player_id
                LIMIT $3
            ),
            saved AS (
                INSERT INTO website.player_server_relationship(player_id, server_id, meet_player_id, total_time_together, last_seen)
                SELECT $2, $1, meet_player_id, total_time_together, last_seen FROM ranked
                ON CONFLICT (player_id, server_id, meet_player_id)
                DO UPDATE SET
                    total_time_together = EXCLUDED.total_time_together,
                    last_seen = EXCLUDED.last_seen
                RETURNING meet_player_id, total_time_together, last_seen
            ),
            mirrored AS (
                INSERT INTO website.player_server_relationship AS rel(player_id, server_id, meet_player_id, total_time_together, last_seen)
                SELECT meet_player_id, $1, $2, total_time_together, last_seen FROM ranked
                ON CONFLICT (player_id, server_id, meet_player_id)
                DO UPDATE SET
                    total_time_together = EXCLUDED.total_time_together,
                    last_seen = EXCLUDED.last_seen
                WHERE EXCLUDED.last_seen >= rel.last_seen
            )
            SELECT
                s.meet_player_id AS \"player_id!\",
                p.player_name AS \"player_name!\",
                s.total_time_together AS \"total_time_together?\",
                s.last_seen AS \"last_seen?\"
            FROM saved s
            JOIN player p ON p.player_id = s.meet_player_id
            ORDER BY s.total_time_together DESC, s.meet_player_id
        ", ctx.data.server_id, ctx.data.player_id, MIGHT_FRIENDS_LIMIT).fetch_all(&mut *tx).await?;

        sqlx::query!("
            INSERT INTO website.player_server_worker(player_id, server_id, type, last_calculated)
            VALUES ($1, $2, $3, $4::text::uuid)
            ON CONFLICT(player_id, server_id, type)
            DO UPDATE SET last_calculated = EXCLUDED.last_calculated
        ", ctx.data.player_id, ctx.data.server_id, MIGHT_FRIENDS_WORKER, ctx.data.current_session)
            .execute(&mut *tx).await?;

        tx.commit().await?;
        Ok(friends)
    }
}


worker_query! {
    PlayerBasicQuery<Vec<DbPlayerHourCount>> => PlayerHourCount, 60 * DAY, Light,
    |self, ctx| format!("player-hour-day:{}:{}:{{session}}", ctx.data.server_id, ctx.data.player_id), {
        sqlx::query_as!(DbPlayerHourCount, "
            WITH join_count AS (
                SELECT player_id, (
                    EXTRACT(hours FROM started_at AT TIME ZONE 'UTC')
                ) hours, COUNT(*) FROM public.player_server_session
                WHERE player_id=$2 AND server_id=$1
                GROUP BY player_id, hours
            ), leave_count AS (
                SELECT player_id, (
                    EXTRACT(hours FROM ended_at AT TIME ZONE 'UTC')
                ) hours, COUNT(*) FROM public.player_server_session
                WHERE player_id=$2 AND server_id=$1
                GROUP BY player_id, hours
            )
            SELECT
                gs hours,
                COALESCE(jc.count, 0) join_counted,
                COALESCE(lc.count, 0) leave_counted
            FROM generate_series(0, 23) gs
            LEFT JOIN join_count jc
            ON jc.hours=gs
            LEFT JOIN leave_count lc
            ON lc.hours=gs
            ORDER BY hours
        ", ctx.data.server_id, ctx.data.player_id).fetch_all(&*ctx.pool).await
    }
}

/// Maps that bring a player online, between `start` and `end`. A "chance" is a start of a map
/// while the player had been offline for over 15 minutes (so a short disconnect is not one); an
/// "early join" is a join within five minutes of a chance. Both sides share that 15-minute rule, so
/// a reconnect can neither count as a join nor leave behind a chance it could never fill. Each
/// map's early-join rate is compared with the player's rate across every map, and only maps they
/// join for clearly more often than usual are kept.
async fn query_map_pull(
    pool: &Pool<Postgres>, server_id: &str, player_id: &str, start: OffsetDateTime, end: OffsetDateTime,
) -> Result<Vec<DbPlayerMapPull>, sqlx::Error> {
    sqlx::query_as!(DbPlayerMapPull, "
        WITH sessions AS (
            SELECT started_at, ended_at,
                   LAG(ended_at) OVER (ORDER BY started_at) AS prev_ended
            FROM player_server_session
            WHERE server_id = $1 AND player_id = $2 AND ended_at IS NOT NULL
        ), span AS (
            SELECT GREATEST(MIN(started_at), $3) AS first_seen, LEAST(MAX(ended_at), $4) AS last_seen
            FROM sessions
            WHERE started_at < $4 AND ended_at > $3
        ), joins AS (
            SELECT started_at, prev_ended FROM sessions
            WHERE started_at >= $3 AND started_at < $4
              AND (prev_ended IS NULL OR started_at - prev_ended > INTERVAL '15 minutes')
        ), early AS (
            SELECT running.map, COUNT(*) AS early_joins
            FROM joins j
            CROSS JOIN LATERAL (
                SELECT smp.map, smp.started_at
                FROM server_map_played smp
                WHERE smp.server_id = $1 AND smp.started_at <= j.started_at
                ORDER BY smp.started_at DESC
                LIMIT 1
            ) running
            WHERE j.started_at - running.started_at <= INTERVAL '5 minutes'
              AND (j.prev_ended IS NULL OR running.started_at - j.prev_ended > INTERVAL '15 minutes')
            GROUP BY running.map
        ), chances AS (
            SELECT smp.map, COUNT(*) AS chances
            FROM server_map_played smp
            CROSS JOIN span
            WHERE smp.server_id = $1
              AND smp.started_at >= span.first_seen AND smp.started_at < span.last_seen
              AND NOT EXISTS (
                  SELECT 1 FROM (
                      SELECT p.ended_at FROM player_server_session p
                      WHERE p.server_id = $1 AND p.player_id = $2 AND p.started_at < smp.started_at
                      ORDER BY p.started_at DESC
                      LIMIT 1
                  ) last_session
                  WHERE COALESCE(last_session.ended_at, 'infinity') > smp.started_at - INTERVAL '15 minutes'
              )
            GROUP BY smp.map
        ), baseline AS (
            SELECT (SELECT SUM(early_joins) FROM early)::float8
                / NULLIF((SELECT SUM(chances) FROM chances), 0)::float8 AS rate
        ), rated AS (
            SELECT e.map, e.early_joins, c.chances,
                   e.early_joins::float8 / c.chances AS join_rate,
                   b.rate AS baseline_rate
            FROM early e
            JOIN chances c ON c.map = e.map
            CROSS JOIN baseline b
            WHERE b.rate > 0
        )
        SELECT map, early_joins, chances, join_rate, baseline_rate,
               join_rate / baseline_rate AS lift
        FROM rated
        WHERE early_joins >= 3 AND join_rate / baseline_rate >= 1.5
        ORDER BY lift DESC, early_joins DESC
        LIMIT 12
    ", server_id, player_id, start, end).fetch_all(pool).await
}

worker_query! {
    PlayerBasicQuery<Vec<DbPlayerMapPull>> => PlayerMapPull, 60 * DAY, Heavy,
    |self, ctx| format!("player-map-pull:{}:{}:{{session}}", ctx.data.server_id, ctx.data.player_id), {
        let end = OffsetDateTime::now_utc() + ::time::Duration::days(1);
        query_map_pull(&ctx.pool, &ctx.data.server_id, &ctx.data.player_id, OffsetDateTime::UNIX_EPOCH, end).await
    }
}

worker_query! {
    PlayerPeriodQuery<Vec<DbPlayerMapPull>> => PlayerPeriodMapPull, period "map-pull", Heavy, |self, ctx| {
        let (start, end) = self.bounds();
        query_map_pull(&ctx.pool, &ctx.data.server_id, &ctx.data.player_id, start, end).await
    }
}

worker_query! {
    PlayerBasicQuery<Vec<DbPlayerOnlineHeatmap>> => PlayerOnlineHeatmap, 60 * DAY, Light,
    |self, ctx| format!("player-online-heatmap:{}:{}:{{session}}", ctx.data.server_id, ctx.data.player_id), {
        sqlx::query_as!(DbPlayerOnlineHeatmap, "
            WITH sessions AS (
                SELECT started_at AT TIME ZONE 'UTC'                AS started_at,
                       COALESCE(ended_at, now()) AT TIME ZONE 'UTC' AS ended_at
                FROM public.player_server_session
                WHERE player_id = $2
                  AND server_id = $1
                  AND started_at IS NOT NULL
                  AND COALESCE(ended_at, now()) > started_at
            ), expanded AS (
                SELECT
                    EXTRACT(hour FROM bucket)::int AS hour_of_day,
                    -- overlap of this session with this specific hour bucket
                    EXTRACT(EPOCH FROM (
                        LEAST(s.ended_at, bucket + INTERVAL '1 hour')
                      - GREATEST(s.started_at, bucket)
                    )) AS seconds_online
                FROM sessions s
                CROSS JOIN LATERAL generate_series(
                    date_trunc('hour', s.started_at),
                    date_trunc('hour', s.ended_at),
                    INTERVAL '1 hour'
                ) AS bucket
            )
            SELECT
                gs                                                            AS hour_of_day,
                ROUND(COALESCE(SUM(e.seconds_online), 0)::numeric / 3600.0, 2)::double precision AS hours_online,
                COUNT(e.hour_of_day)                                          AS online_count
            FROM generate_series(0, 23) gs
            LEFT JOIN expanded e ON e.hour_of_day = gs
            GROUP BY gs
            ORDER BY gs
        ", ctx.data.server_id, ctx.data.player_id).fetch_all(&*ctx.pool).await
    }
}
worker_query! {
    PlayerGlobalQuery<DbGlobalPlaytimeSnapshot> => PlayerGlobalSnapshot, 60, Light,
    |self, ctx| global_snapshot_key(&ctx.data.canonical_id), {
        let canonical_id = &ctx.data.canonical_id;

        let stored = sqlx::query_as!(DbPlayerGlobalPlaytime, "
            SELECT total_playtime, casual_playtime, tryhard_playtime, category,
                   server_count, community_count, global_rank, casual_rank, tryhard_rank,
                   rank_calculated_at, calculated_at
            FROM website.player_global_playtime
            WHERE player_id = $1
        ", canonical_id).fetch_optional(&*ctx.pool).await?;

        let latest_ended_at: Option<OffsetDateTime> = sqlx::query_scalar!("
            WITH user_players AS (
                SELECT player_id FROM player WHERE player_id = $1 OR associated_player_id = $1
            )
            SELECT MAX(pss.ended_at)
            FROM player_server_session pss
            JOIN user_players up ON up.player_id = pss.player_id
            WHERE pss.ended_at IS NOT NULL
        ", canonical_id).fetch_one(&*ctx.pool).await?;

        let is_outdated = match stored.as_ref().and_then(|s| s.calculated_at) {
            None => true,
            Some(calculated_at) => latest_ended_at.is_some_and(|ended| ended > calculated_at),
        };

        let snapshot = match (is_outdated, stored) {
            (false, Some(row)) => DbGlobalPlaytimeSnapshot {
                total_playtime: Some(row.total_playtime),
                casual_playtime: Some(row.casual_playtime),
                tryhard_playtime: Some(row.tryhard_playtime),
                category: row.category,
                server_count: row.server_count as i64,
                community_count: row.community_count as i64,
                global_rank: row.global_rank,
                casual_rank: row.casual_rank,
                tryhard_rank: row.tryhard_rank,
                is_outdated: false,
                calculated_at: row.calculated_at,
                rank_calculated_at: row.rank_calculated_at,
            },
            (_, stored) => {
                let sums = sqlx::query_as!(DbGlobalSums, "
                    WITH user_players AS (
                        SELECT player_id FROM player WHERE player_id = $1 OR associated_player_id = $1
                    ),
                    sums AS (
                        SELECT SUM(pp.total_playtime) AS total_playtime,
                               SUM(pp.casual_playtime) AS casual_playtime,
                               SUM(pp.tryhard_playtime) AS tryhard_playtime,
                               SUM(pp.tracked_playtime) AS tracked_playtime,
                               COUNT(DISTINCT pp.server_id) AS server_count,
                               COUNT(DISTINCT s.community_id) AS community_count
                        FROM website.player_playtime pp
                        JOIN user_players up ON up.player_id = pp.player_id
                        JOIN server s ON s.server_id = pp.server_id
                    )
                    SELECT total_playtime, casual_playtime, tryhard_playtime,
                           server_count, community_count,
                           CASE
                               WHEN tracked_playtime < INTERVAL '5 hours' THEN NULL
                               WHEN EXTRACT(EPOCH FROM casual_playtime) / NULLIF(EXTRACT(EPOCH FROM tracked_playtime), 0) >= 0.6 THEN 'casual'
                               WHEN EXTRACT(EPOCH FROM tryhard_playtime) / NULLIF(EXTRACT(EPOCH FROM tracked_playtime), 0) >= 0.6 THEN 'tryhard'
                               WHEN EXTRACT(EPOCH FROM tryhard_playtime) / NULLIF(EXTRACT(EPOCH FROM tracked_playtime), 0) BETWEEN 0.4 AND 0.6 THEN 'mixed'
                               ELSE NULL
                           END AS category
                    FROM sums
                ", canonical_id).fetch_one(&*ctx.pool).await?;

                DbGlobalPlaytimeSnapshot {
                    total_playtime: sums.total_playtime,
                    casual_playtime: sums.casual_playtime,
                    tryhard_playtime: sums.tryhard_playtime,
                    category: sums.category,
                    server_count: sums.server_count.unwrap_or(0),
                    community_count: sums.community_count.unwrap_or(0),
                    global_rank: stored.as_ref().and_then(|r| r.global_rank),
                    casual_rank: stored.as_ref().and_then(|r| r.casual_rank),
                    tryhard_rank: stored.as_ref().and_then(|r| r.tryhard_rank),
                    is_outdated: true,
                    calculated_at: stored.as_ref().and_then(|r| r.calculated_at),
                    rank_calculated_at: stored.and_then(|r| r.rank_calculated_at),
                }
            }
        };
        Ok(snapshot)
    }
}

worker_query! {
    PlayerPeriodQuery<Vec<DbPlayerMapPlayed>> => PlayerPeriodMapPlayed, period "map-played", Heavy, |self, ctx| {
        let (start, end) = self.bounds();
        sqlx::query_as!(DbPlayerMapPlayed, "
            SELECT
                sm.server_id,
                sm.map,
                SUM(
                    LEAST(pss.ended_at, sm.ended_at, $4)
                    - GREATEST(pss.started_at, sm.started_at, $3)
                ) AS played
            FROM player_server_session pss
            JOIN server_map_played sm ON sm.server_id = pss.server_id
                AND sm.started_at < LEAST(pss.ended_at, $4)
                AND COALESCE(sm.ended_at, pss.ended_at) > GREATEST(pss.started_at, $3)
            WHERE pss.server_id = $2
              AND pss.player_id = $1
              AND pss.ended_at IS NOT NULL
              AND pss.started_at < $4
              AND pss.ended_at > $3
            GROUP BY sm.server_id, sm.map
            ORDER BY played DESC
        ", ctx.data.player_id, ctx.data.server_id, start, end).fetch_all(&*ctx.pool).await
    }
}

worker_query! {
    PlayerPeriodQuery<DbPlayerDetail> => PlayerPeriodDetail, period "detail", Heavy, |self, ctx| {
        let player = get_player(&ctx.pool, &ctx.cache, &ctx.data.player_id).await
            .ok_or(sqlx::Error::RowNotFound)?;

        let maps_query: PlayerPeriodQuery<Vec<DbPlayerMapPlayed>> = PlayerPeriodQuery::raw(ctx.clone());
        let maps = maps_query.execute().await?;

        if let Ok(json) = serde_json::to_string(&maps) {
            let (_, maps_key, _) = RefreshJob::for_session(&maps_query, &ctx.data.current_session, None);
            BackgroundWorker::new(ctx.cache.clone()).cache_raw(&maps_key, &json, maps_query.ttl()).await;
        }

        let infos = fetch_map_infos(&ctx.pool, &ctx.data.server_id).await?;
        let split = split_playtime(&maps, &infos);
        let interval = |d: Duration| -> Option<PgInterval> { d.try_into().ok() };

        Ok(DbPlayerDetail {
            player_id: player.player_id,
            player_name: player.player_name,
            created_at: player.created_at,
            category: split.category(),
            tryhard_playtime: interval(split.tryhard),
            casual_playtime: interval(split.casual),
            mixed_playtime: interval(split.mixed),
            total_playtime: interval(split.total),
            rank: None,
            online_since: None,
            last_played: None,
            last_played_ended: None,
            last_played_duration: None,
            associated_player_id: player.associated_player_id,
        })
    }
}

worker_query! {
    PlayerPeriodQuery<Vec<DbPlayerSessionTime>> => PlayerPeriodSessionTime, period "session-v2", Light, |self, ctx| {
        let (start, end) = self.bounds();
        sqlx::query_as!(DbPlayerSessionTime, "
            WITH bounded AS (
                SELECT GREATEST(started_at, $3) AS started_at, LEAST(ended_at, $4) AS ended_at
                FROM public.player_server_session
                WHERE player_id = $1 AND server_id = $2
                  AND started_at < $4 AND ended_at > $3
            )
            SELECT
                d.day AS bucket_time,
                ROUND((
                    SUM(EXTRACT(EPOCH FROM (LEAST(ended_at, d.day + INTERVAL '24 hours') - GREATEST(started_at, d.day)))) / 3600
                )::numeric, 2)::double precision AS hour_duration
            FROM bounded
            CROSS JOIN LATERAL generate_series(
                DATE_TRUNC('day', started_at AT TIME ZONE 'UTC'),
                DATE_TRUNC('day', ended_at AT TIME ZONE 'UTC'),
                INTERVAL '1 day'
            ) AS g(utc_day)
            CROSS JOIN LATERAL (SELECT g.utc_day AT TIME ZONE 'UTC' AS day) d
            WHERE ended_at > d.day
            GROUP BY bucket_time
            ORDER BY bucket_time;
        ", ctx.data.player_id, ctx.data.server_id, start, end).fetch_all(&*ctx.pool).await
    }
}

worker_query! {
    PlayerPeriodQuery<Vec<DbPlayerHourCount>> => PlayerPeriodHourCount, period "hour-day", Light, |self, ctx| {
        let (start, end) = self.bounds();
        sqlx::query_as!(DbPlayerHourCount, "
            WITH join_count AS (
                SELECT player_id, (
                    EXTRACT(hours FROM started_at AT TIME ZONE 'UTC')
                ) hours, COUNT(*) FROM public.player_server_session
                WHERE player_id=$2 AND server_id=$1 AND ended_at IS NOT NULL
                  AND started_at >= $3 AND started_at < $4
                GROUP BY player_id, hours
            ), leave_count AS (
                SELECT player_id, (
                    EXTRACT(hours FROM ended_at AT TIME ZONE 'UTC')
                ) hours, COUNT(*) FROM public.player_server_session
                WHERE player_id=$2 AND server_id=$1
                  AND ended_at >= $3 AND ended_at < $4
                GROUP BY player_id, hours
            )
            SELECT
                gs hours,
                COALESCE(jc.count, 0) join_counted,
                COALESCE(lc.count, 0) leave_counted
            FROM generate_series(0, 23) gs
            LEFT JOIN join_count jc
            ON jc.hours=gs
            LEFT JOIN leave_count lc
            ON lc.hours=gs
            ORDER BY hours
        ", ctx.data.server_id, ctx.data.player_id, start, end).fetch_all(&*ctx.pool).await
    }
}

worker_query! {
    PlayerPeriodQuery<Vec<DbPlayerOnlineHeatmap>> => PlayerPeriodOnlineHeatmap, period "online-heatmap", Light, |self, ctx| {
        let (start, end) = self.bounds();
        sqlx::query_as!(DbPlayerOnlineHeatmap, "
            WITH sessions AS (
                SELECT GREATEST(started_at, $3) AT TIME ZONE 'UTC' AS started_at,
                       LEAST(ended_at, $4) AT TIME ZONE 'UTC'      AS ended_at
                FROM public.player_server_session
                WHERE player_id = $2
                  AND server_id = $1
                  AND ended_at IS NOT NULL
                  AND started_at < $4
                  AND ended_at > $3
            ), expanded AS (
                SELECT
                    EXTRACT(hour FROM bucket)::int AS hour_of_day,
                    EXTRACT(EPOCH FROM (
                        LEAST(s.ended_at, bucket + INTERVAL '1 hour')
                      - GREATEST(s.started_at, bucket)
                    )) AS seconds_online
                FROM sessions s
                CROSS JOIN LATERAL generate_series(
                    date_trunc('hour', s.started_at),
                    date_trunc('hour', s.ended_at),
                    INTERVAL '1 hour'
                ) AS bucket
            )
            SELECT
                gs                                                            AS hour_of_day,
                ROUND(COALESCE(SUM(e.seconds_online), 0)::numeric / 3600.0, 2)::double precision AS hours_online,
                COUNT(e.hour_of_day)                                          AS online_count
            FROM generate_series(0, 23) gs
            LEFT JOIN expanded e ON e.hour_of_day = gs
            GROUP BY gs
            ORDER BY gs
        ", ctx.data.server_id, ctx.data.player_id, start, end).fetch_all(&*ctx.pool).await
    }
}

worker_query! {
    PlayerPeriodQuery<Vec<DbPlayerRegionTime>> => PlayerPeriodRegionTime, period "region", Light, |self, ctx| {
        let (start, end) = self.bounds();
        sqlx::query_as!(DbPlayerRegionTime, "
            WITH bounded AS (
                SELECT
                    session_id,
                    GREATEST(started_at, $3) AS started_at,
                    LEAST(ended_at, $4) AS ended_at
                FROM player_server_session
                WHERE player_id = $1 AND server_id = $2
                  AND started_at < $4 AND ended_at > $3
            ),
            session_days AS (
                SELECT
                    s.session_id,
                    generate_series(
                    date_trunc('day', s.started_at),
                    date_trunc('day', s.ended_at),
                    interval '1 day'
                    ) AS session_day,
                    s.started_at,
                    s.ended_at
                FROM bounded s
            ),
            region_intervals AS (
                SELECT
                    sd.session_id,
                    rt.region_id,
                    s.region_start,
                    s.region_end,
                    sd.started_at,
                    sd.ended_at
                FROM session_days sd
                CROSS JOIN region_time rt
                CROSS JOIN LATERAL (
                    VALUES
                        (
                            ((sd.session_day::date || ' ' || rt.start_time::text)::timestamptz),
                            CASE
                                WHEN rt.start_time < rt.end_time THEN
                                    ((sd.session_day::date || ' ' || rt.end_time::text)::timestamptz)
                                ELSE
                                    (((sd.session_day::date + 1)::date || ' 00:00:00' || right(rt.end_time::text, length(rt.end_time::text) - 8))::timestamptz)
                            END
                        ),
                        (
                            ((sd.session_day::date || ' 00:00:00' || right(rt.end_time::text, length(rt.end_time::text) - 8))::timestamptz),
                            CASE
                                WHEN rt.start_time < rt.end_time THEN
                                    NULL
                                ELSE
                                    ((sd.session_day::date || ' ' || rt.end_time::text)::timestamptz)
                            END
                        )
                ) AS s(region_start, region_end)
                WHERE s.region_end IS NOT NULL
            ),
            session_region_overlap AS (
                SELECT
                    session_id,
                    region_id,
                    GREATEST(region_start, started_at) AS overlap_start,
                    LEAST(region_end, ended_at) AS overlap_end
                FROM region_intervals
                WHERE LEAST(region_end, ended_at) > GREATEST(region_start, started_at)
            ), finished AS (
                SELECT
                region_id,
                sum(overlap_end - overlap_start) AS played_time
                FROM session_region_overlap
                GROUP BY region_id
            )
            SELECT *,
                (SELECT region_name FROM region_time WHERE region_id=o.region_id LIMIT 1) AS region_name
            FROM finished o
            ORDER BY o.played_time
        ", ctx.data.player_id, ctx.data.server_id, start, end)
            .fetch_all(&*ctx.pool).await
    }
}

worker_query! {
    PlayerPeriodQuery<Vec<DbPlayerSeen>> => PlayerPeriodPlayedWith, period "played-with-v2", Heavy, |self, ctx| {
        let (start, end) = self.bounds();

        let mut tx = ctx.pool.begin().await?;
        sqlx::query("SET LOCAL jit = off").execute(&mut *tx).await?;
        sqlx::query("SET LOCAL statement_timeout = '60s'").execute(&mut *tx).await?;

        let friends = sqlx::query_as!(DbPlayerSeen, "
            WITH target AS NOT MATERIALIZED (
                SELECT GREATEST(started_at, $3) AS started_at, LEAST(ended_at, $4) AS ended_at
                FROM player_server_session
                WHERE server_id = $1 AND player_id = $2 AND ended_at IS NOT NULL
                  AND started_at < $4 AND ended_at > $3
            ),
            pairs AS (
                SELECT s2.player_id, t.started_at AS ts, t.ended_at AS te, s2.started_at AS ss, s2.ended_at AS se
                FROM target t
                JOIN player_server_session s2
                  ON s2.server_id = $1
                 AND s2.started_at >= t.started_at - INTERVAL '1 day'
                 AND s2.started_at < t.ended_at
                 AND s2.ended_at > t.started_at
                 AND s2.player_id <> $2
                 AND NOT EXISTS (SELECT 1 FROM bot_player b WHERE b.player_id = s2.player_id)
                UNION ALL
                SELECT s2.player_id, t.started_at, t.ended_at, s2.started_at, t.ended_at
                FROM target t
                JOIN player_server_session s2
                  ON s2.server_id = $1
                 AND s2.ended_at IS NULL
                 AND s2.started_at >= t.started_at - INTERVAL '1 day'
                 AND s2.started_at < t.ended_at
                 AND s2.player_id <> $2
                 AND NOT EXISTS (SELECT 1 FROM bot_player b WHERE b.player_id = s2.player_id)
            ),
            ranked AS (
                SELECT
                    player_id AS meet_player_id,
                    SUM(LEAST(te, se) - GREATEST(ts, ss)) AS total_time_together,
                    MAX(LEAST(te, se)) AS last_seen
                FROM pairs
                GROUP BY player_id
                ORDER BY total_time_together DESC, player_id
                LIMIT $5
            )
            SELECT
                r.meet_player_id AS \"player_id!\",
                p.player_name AS \"player_name!\",
                r.total_time_together AS \"total_time_together?\",
                r.last_seen AS \"last_seen?\"
            FROM ranked r
            JOIN player p ON p.player_id = r.meet_player_id
            ORDER BY r.total_time_together DESC, r.meet_player_id
        ", ctx.data.server_id, ctx.data.player_id, start, end, MIGHT_FRIENDS_LIMIT).fetch_all(&mut *tx).await?;

        tx.commit().await?;
        Ok(friends)
    }
}

pub struct PlayerWorker {
    background_worker: Arc<BackgroundWorker>,
    pool: Arc<Pool<Postgres>>,
}

impl PlayerWorker {
    pub fn new(cache: Arc<FastCache>, pool: Arc<Pool<Postgres>>) -> Self {
        Self {
            background_worker: Arc::new(BackgroundWorker::new(cache)),
            pool,
        }
    }

    async fn query_player<T: Cacheable>(&self, context: &PlayerContext) -> WorkResult<T>
    where PlayerBasicQuery<T>: WorkerQuery<T, Error = sqlx::Error>,
    {
        Ok(self.query_player_cached(context).await?.result)
    }

    async fn query_player_cached<T: Cacheable>(&self, context: &PlayerContext) -> WorkResult<CachedResult<T>>
    where PlayerBasicQuery<T>: WorkerQuery<T, Error = sqlx::Error>,
    {
        let query = PlayerBasicQuery::new(context, self.pool.clone(), self.background_worker.cache.clone());
        self.background_worker.execute_with_session_fallback(
            query,
            &context.cache_key.current,
            context.cache_key.previous.as_deref(),
        ).await
    }

    fn period_query<T>(&self, context: &PlayerContext, period: TimePeriod) -> PlayerPeriodQuery<T> {
        PlayerPeriodQuery::new(context, period, self.pool.clone(), self.background_worker.cache.clone())
    }

    async fn query_player_period<T: Cacheable>(&self, context: &PlayerContext, period: TimePeriod) -> WorkResult<CachedResult<T>>
    where PlayerPeriodQuery<T>: WorkerQuery<T, Error = sqlx::Error>,
    {
        let (job, current_key, fallback_key) = self.period_query::<T>(context, period).period_keys(&context.cache_key);
        self.background_worker.get_with_fallback(&current_key, fallback_key.as_deref(), job).await
    }

    async fn query_player_or_period<T: Cacheable>(&self, context: &PlayerContext, period: Option<TimePeriod>) -> WorkResult<T>
    where
        PlayerBasicQuery<T>: WorkerQuery<T, Error = sqlx::Error>,
        PlayerPeriodQuery<T>: WorkerQuery<T, Error = sqlx::Error>,
    {
        match period {
            Some(period) => Ok(self.query_player_period(context, period).await?.result),
            None => self.query_player(context).await,
        }
    }

    async fn query_player_execute<T: Cacheable>(&self, context: &PlayerContext) -> WorkResult<T>
    where PlayerBasicQuery<T>: WorkerQuery<T, Error = sqlx::Error>,
    {
        let query = PlayerBasicQuery::new(context, self.pool.clone(), self.background_worker.cache.clone());
        Ok(self.background_worker.execute_get(query, &context.cache_key.current).await?.result)
    }
    async fn query_player_execute_session<T: Cacheable>(&self, context: &PlayerContext, session_id: &str) -> WorkResult<T>
    where PlayerSessionQuery<T>: WorkerQuery<T, Error = sqlx::Error>,
    {
        let query = PlayerSessionQuery::new(context, self.pool.clone(), self.background_worker.cache.clone(), session_id);
        Ok(self.background_worker.execute_get(query, &context.cache_key.current).await?.result)
    }
    pub async fn get_player_sessions(&self, context: &PlayerContext, period: Option<TimePeriod>) -> WorkResult<Vec<PlayerSessionTime>> {
        let result: Vec<DbPlayerSessionTime> = self.query_player_or_period(context, period).await?;
        Ok(result.iter_into())
    }

    pub async fn get_player_approximate_friend(&self, context: &PlayerContext, session_id: &str) -> WorkResult<Vec<PlayerSeen>> {
        let result: Vec<DbPlayerSeen> = self.query_player_execute_session(context, session_id).await?;
        Ok(result.iter_into())
    }
    async fn might_friends_calculated(
        &self, context: &PlayerContext,
    ) -> Result<Option<DbMightFriendsCalculated>, sqlx::Error> {
        sqlx::query_as!(DbMightFriendsCalculated, "
            SELECT w.last_calculated::TEXT AS \"last_calculated!\", s.ended_at
            FROM website.player_server_worker w
            JOIN player_server_session s ON s.session_id = w.last_calculated
            WHERE w.player_id = $1 AND w.server_id = $2 AND w.type = $3
        ", context.player.player_id, context.server.server_id, MIGHT_FRIENDS_WORKER)
            .fetch_optional(&*self.pool).await
    }

    fn might_friends_query(&self, context: &PlayerContext) -> PlayerBasicQuery<Vec<DbPlayerSeen>> {
        PlayerBasicQuery::new(context, self.pool.clone(), self.background_worker.cache.clone())
    }

    pub async fn get_might_friends(
        &self, context: &PlayerContext, search: Option<&str>, page: i64, period: Option<TimePeriod>,
    ) -> WorkResult<PlayerMightFriendsPage> {
        let search = search
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(|q| q.to_lowercase());
        if let Some(period) = period {
            return self.get_period_played_with(context, search.as_deref(), page, period).await;
        }
        let pattern = search.as_deref().map(escape_like);

        let mut rows = sqlx::query_as!(DbPlayerMightFriend, "
            SELECT
                r.meet_player_id AS player_id,
                p.player_name,
                r.total_time_together AS \"total_time_together?\",
                r.last_seen AS \"last_seen?\",
                COALESCE(ua.anonymized, FALSE) AS \"is_anonymous!\",
                COUNT(*) OVER() AS total_rows
            FROM website.player_server_relationship r
            JOIN player p ON p.player_id = r.meet_player_id
            JOIN server s ON s.server_id = r.server_id
            LEFT JOIN website.effective_user_anonymization ua
                   ON ua.user_id::TEXT = COALESCE(p.associated_player_id, p.player_id)
                  AND ua.community_id = s.community_id
            WHERE r.player_id = $1 AND r.server_id = $2
              AND NOT EXISTS (SELECT 1 FROM bot_player b WHERE b.player_id = r.meet_player_id)
              AND ($3::TEXT IS NULL OR (
                    NOT COALESCE(ua.anonymized, FALSE)
                    AND p.player_name ILIKE '%' || $3 || '%'
              ))
            ORDER BY r.total_time_together DESC, r.meet_player_id
            LIMIT $4 OFFSET $5
        ", context.player.player_id, context.server.server_id, pattern, PLAYED_WITH_PAGE_SIZE, page.max(0) * PLAYED_WITH_PAGE_SIZE)
            .fetch_all(&*self.pool).await?;

        let mut total_rows = rows.first().and_then(|r| r.total_rows).unwrap_or_default();
        let mut live_search = false;
        if let Some(search) = search.as_deref() {
            if rows.is_empty() && page <= 0 && search.chars().count() >= LIVE_SEARCH_MIN_CHARS {
                rows = self.search_played_with_live(context, search).await?;
                total_rows = rows.len() as i64;
                live_search = true;
            }
        }

        let calculated = self.might_friends_calculated(context).await?;
        let (job, _, _) = RefreshJob::for_session(&self.might_friends_query(context), &context.cache_key.current, None);
        let is_calculating = self.background_worker.is_inflight(&job.cache_key).await;

        Ok(PlayerMightFriendsPage {
            total_pages: (total_rows + PLAYED_WITH_PAGE_SIZE - 1) / PLAYED_WITH_PAGE_SIZE,
            rows: rows.iter_into(),
            is_stale: context.cache_key.current != PLAYER_DEFAULT_KEY
                && calculated.as_ref().map(|c| c.last_calculated.as_str()) != Some(context.cache_key.current.as_str()),
            calculated_at: calculated.and_then(|c| c.ended_at).map(db_to_utc),
            is_calculating,
            live_search,
        })
    }

    async fn get_period_played_with(
        &self, context: &PlayerContext, search: Option<&str>, page: i64, period: TimePeriod,
    ) -> WorkResult<PlayerMightFriendsPage> {
        let query: PlayerPeriodQuery<Vec<DbPlayerSeen>> = self.period_query(context, period);
        let (job, current_key, fallback_key) = query.period_keys(&context.cache_key);
        let inflight_key = job.cache_key.clone();

        let cached: Option<Vec<DbPlayerSeen>> = if search.is_some() {
            match self.background_worker.peek(&current_key).await {
                Some(rows) => Some(rows),
                None => match fallback_key.as_deref() {
                    Some(fallback) => self.background_worker.peek(fallback).await,
                    None => None,
                },
            }
        } else {
            match self.background_worker.get_with_fallback(&current_key, fallback_key.as_deref(), job).await {
                Ok(cached) => Some(cached.result),
                Err(WorkError::Calculating) => None,
                Err(e) => return Err(e),
            }
        };
        let is_calculating = self.background_worker.is_inflight(&inflight_key).await;

        let seen = cached.unwrap_or_default();
        let ids: Vec<String> = seen.iter().map(|row| row.player_id.clone()).collect();
        let anonymized = self.anonymized_among(context, &ids).await?;
        let mut rows: Vec<DbPlayerMightFriend> = seen.into_iter()
            .map(|row| DbPlayerMightFriend {
                is_anonymous: anonymized.contains(&row.player_id),
                player_id: row.player_id,
                player_name: row.player_name,
                total_time_together: row.total_time_together,
                last_seen: row.last_seen,
                total_rows: None,
            })
            .collect();
        if let Some(search) = search {
            rows.retain(|row| !row.is_anonymous && row.player_name.to_lowercase().contains(search));
        }

        let total_rows = rows.len() as i64;
        let page_rows: Vec<DbPlayerMightFriend> = rows.into_iter()
            .skip((page.max(0) * PLAYED_WITH_PAGE_SIZE) as usize)
            .take(PLAYED_WITH_PAGE_SIZE as usize)
            .collect();

        Ok(PlayerMightFriendsPage {
            total_pages: (total_rows + PLAYED_WITH_PAGE_SIZE - 1) / PLAYED_WITH_PAGE_SIZE,
            rows: page_rows.iter_into(),
            calculated_at: None,
            is_stale: false,
            is_calculating,
            live_search: false,
        })
    }

    async fn anonymized_among(
        &self, context: &PlayerContext, player_ids: &[String],
    ) -> Result<std::collections::HashSet<String>, sqlx::Error> {
        if player_ids.is_empty() {
            return Ok(Default::default());
        }
        let rows = sqlx::query_scalar!("
            SELECT p.player_id
            FROM player p
            JOIN server s ON s.server_id = $2
            JOIN website.effective_user_anonymization ua
                 ON ua.user_id::TEXT = COALESCE(p.associated_player_id, p.player_id)
                AND ua.community_id = s.community_id
            WHERE p.player_id = ANY($1) AND COALESCE(ua.anonymized, FALSE)
        ", player_ids, context.server.server_id).fetch_all(&*self.pool).await?;
        Ok(rows.into_iter().collect())
    }

    pub async fn calculate_might_friends(&self, context: &PlayerContext) -> WorkResult<MightFriendsCalculateStatus> {
        let current = &context.cache_key.current;
        if current == PLAYER_DEFAULT_KEY {
            return Ok(MightFriendsCalculateStatus::NoSessions);
        }
        let calculated = self.might_friends_calculated(context).await?;
        if calculated.as_ref().map(|c| &c.last_calculated) == Some(current) {
            return Ok(MightFriendsCalculateStatus::UpToDate);
        }
        let (job, _, _) = RefreshJob::for_session(&self.might_friends_query(context), current, None);
        if self.background_worker.is_inflight(&job.cache_key).await {
            return Ok(MightFriendsCalculateStatus::Calculating);
        }
        self.background_worker.enqueue_refresh_job(job).await;
        Ok(MightFriendsCalculateStatus::Queued)
    }

    async fn search_played_with_live(
        &self, context: &PlayerContext, search: &str,
    ) -> Result<Vec<DbPlayerMightFriend>, sqlx::Error> {
        let pool = &*self.pool;
        let server_id = &context.server.server_id;
        let player_id = &context.player.player_id;
        let pattern = escape_like(search);
        let func = || sqlx::query_as!(DbPlayerMightFriend, "
            WITH candidates AS (
                SELECT spn.player_id, spn.player_name
                FROM server_player_names spn
                JOIN player p ON p.player_id = spn.player_id
                JOIN server s ON s.server_id = spn.server_id
                LEFT JOIN website.effective_user_anonymization ua
                       ON ua.user_id::TEXT = COALESCE(p.associated_player_id, p.player_id)
                      AND ua.community_id = s.community_id
                WHERE spn.server_id = $1 AND spn.player_id <> $2
                  AND LOWER(spn.player_name) LIKE '%' || $3 || '%'
                  AND NOT COALESCE(ua.anonymized, FALSE)
                  AND NOT EXISTS (SELECT 1 FROM bot_player b WHERE b.player_id = spn.player_id)
                ORDER BY
                    LOWER(spn.player_name) = $4 DESC,
                    LOWER(spn.player_name) LIKE $3 || '%' DESC,
                    LENGTH(spn.player_name),
                    spn.player_id
                LIMIT 100
            ),
            target AS NOT MATERIALIZED (
                SELECT started_at, ended_at
                FROM player_server_session
                WHERE server_id = $1 AND player_id = $2 AND ended_at IS NOT NULL
            ),
            pairs AS (
                SELECT c.player_id, t.started_at AS ts, t.ended_at AS te, s2.started_at AS ss, s2.ended_at AS se
                FROM candidates c
                CROSS JOIN target t
                JOIN player_server_session s2
                  ON s2.server_id = $1 AND s2.player_id = c.player_id
                 AND s2.started_at >= t.started_at - INTERVAL '1 day'
                 AND s2.started_at < t.ended_at
                 AND s2.ended_at > t.started_at
                UNION ALL
                SELECT c.player_id, t.started_at, t.ended_at, s2.started_at, t.ended_at
                FROM candidates c
                CROSS JOIN target t
                JOIN player_server_session s2
                  ON s2.server_id = $1 AND s2.player_id = c.player_id
                 AND s2.ended_at IS NULL
                 AND s2.started_at >= t.started_at - INTERVAL '1 day'
                 AND s2.started_at < t.ended_at
            )
            SELECT
                c.player_id AS \"player_id!\",
                c.player_name AS \"player_name!\",
                SUM(LEAST(pr.te, pr.se) - GREATEST(pr.ts, pr.ss)) AS \"total_time_together?\",
                MAX(LEAST(pr.te, pr.se)) AS \"last_seen?\",
                FALSE AS \"is_anonymous!\",
                NULL::BIGINT AS total_rows
            FROM pairs pr
            JOIN candidates c ON c.player_id = pr.player_id
            GROUP BY c.player_id, c.player_name
            ORDER BY 3 DESC, c.player_id
        ", server_id, player_id, pattern, search).fetch_all(pool);

        let key = format!("player-played-with-search:{server_id}:{player_id}:{}:{search}", context.cache_key.current);
        Ok(cached_response(&key, &self.background_worker.cache, DAY, func).await?.result)
    }

    pub async fn get_most_played_maps(&self, context: &PlayerContext, period: Option<TimePeriod>) -> WorkResult<Vec<PlayerMostPlayedMap>>{
        if let Some(period) = period {
            let result: CachedResult<Vec<DbPlayerMapPlayed>> = self.query_player_period(context, period).await?;
            return Ok(result.result.iter_into());
        }
        let result: Vec<DbPlayerMapPlayed> = self.query_player(context).await?;
        let values: Vec<PlayerMostPlayedMap> = result.iter_into();
        if self.is_bot(context).await? {
            return Ok(values);
        }
        let ranks: Vec<DbMapRank> = self.query_player_execute(context).await?;
        let mut mapped_ranks: HashMap<String, MapRank> = HashMap::new();
        for rank in ranks{
            let map_rank: MapRank = rank.into();
            mapped_ranks.insert(map_rank.map.clone(), map_rank);
        }
        Ok(values
            .into_iter()
            .map(|mut e| {
                e.rank = mapped_ranks.get(&e.map).map(|e| e.rank).unwrap_or_default();
                e
            })
            .collect())

    }
    pub async fn get_regions(&self, context: &PlayerContext, period: Option<TimePeriod>) -> WorkResult<Vec<PlayerRegionTime>>{
        let result: Vec<DbPlayerRegionTime> = self.query_player_or_period(context, period).await?;
        Ok(result.iter_into())
    }
    pub async fn get_external_stats(&self, context: &PlayerContext, source: ExternalStatsSource) -> WorkResult<PlayerExternalStats>{
        match source {
            ExternalStatsSource::Gfl => {
                let stats: DbGflPlayerStats = self.query_external_stats(context, true).await?;
                Ok(PlayerExternalStats::Gfl(stats.into()))
            }
            ExternalStatsSource::Nide => {
                let stats: DbNidePlayerStats = self.query_external_stats(context, false).await?;
                Ok(PlayerExternalStats::Nide(stats.into()))
            }
            ExternalStatsSource::Mapeadores => {
                let stats: DbMapeadoresPlayerStats = self.query_external_stats(context, false).await?;
                Ok(PlayerExternalStats::Mapeadores(stats.into()))
            }
            ExternalStatsSource::Runaway => {
                let stats: DbRunawayPlayerStats = self.query_external_stats(context, false).await?;
                Ok(PlayerExternalStats::Runaway(stats.into()))
            }
            ExternalStatsSource::Skial => {
                let stats: DbSkialPlayerStats = self.query_external_stats(context, false).await?;
                Ok(PlayerExternalStats::Skial(stats.into()))
            }
        }
    }
    async fn query_external_stats<T: Cacheable>(&self, context: &PlayerContext, queued: bool) -> WorkResult<T>
    where PlayerBasicQuery<Option<T>>: WorkerQuery<Option<T>, Error = sqlx::Error>,
    {
        let query = PlayerBasicQuery::new(
            context,
            self.pool.clone(),
            self.background_worker.cache.clone(),
        );
        let result: CachedResult<Option<T>> = if queued {
            self.background_worker.execute_queued(query).await?
        } else {
            self.background_worker.execute_get(query, &context.cache_key.current).await?
        };
        result.result.ok_or(WorkError::NotFound)
    }
    pub async fn get_detail(&self, context: &PlayerContext, period: Option<TimePeriod>) -> WorkResult<DetailedPlayer>{
        if let Some(period) = period {
            return self.get_period_detail(context, period).await;
        }
        let (detail_db, is_stale): (DbPlayerDetail, bool) = match self.query_player_cached(context).await {
            Ok(cached) => (cached.result, cached.backup),
            Err(WorkError::Calculating) => (
                self.fetch_stored_detail(context)
                    .await?
                    .filter(|detail| detail.total_playtime.is_some())
                    .ok_or(WorkError::Calculating)?,
                true,
            ),
            Err(e) => return Err(e),
        };
        let mut detail: DetailedPlayer = detail_db.into();
        detail.is_stale = is_stale;
        if is_stale {
            detail.calculated_at = self.fetch_playtime_calculated_at(context).await?;
        }
        self.attach_external_playtime(context, &mut detail).await?;
        self.attach_standing(context, &mut detail).await?;
        Ok(detail)
    }

    async fn get_period_detail(&self, context: &PlayerContext, period: TimePeriod) -> WorkResult<DetailedPlayer>{
        let cached: CachedResult<DbPlayerDetail> = self.query_player_period(context, period).await?;
        let mut detail: DetailedPlayer = cached.result.into();
        detail.is_stale = cached.backup;
        detail.is_bot = self.is_bot(context).await?;
        self.attach_aliases(context, &mut detail).await?;
        Ok(detail)
    }

    async fn fetch_playtime_calculated_at(
        &self, context: &PlayerContext,
    ) -> Result<Option<DateTime<Utc>>, sqlx::Error>{
        let player_id = &context.player.player_id;
        let server_id = &context.server.server_id;

        let ended_at = sqlx::query_scalar!("
            SELECT s.ended_at
            FROM website.player_server_worker w
            JOIN player_server_session s ON s.session_id = w.last_calculated
            WHERE w.player_id = $1 AND w.server_id = $2 AND w.type = 'player_playtime'
            LIMIT 1
        ", player_id, server_id).fetch_optional(&*self.pool).await?;

        Ok(ended_at.flatten().map(db_to_utc))
    }

    pub async fn get_detail_stored(&self, context: &PlayerContext) -> WorkResult<DetailedPlayer>{
        let Some(detail_db) = self.fetch_stored_detail(context).await? else {
            return Err(WorkError::NotFound);
        };
        let mut detail: DetailedPlayer = detail_db.into();
        detail.is_stale = true;
        detail.calculated_at = self.fetch_playtime_calculated_at(context).await?;
        self.attach_external_playtime(context, &mut detail).await?;
        self.attach_standing(context, &mut detail).await?;
        Ok(detail)
    }

    async fn is_bot(&self, context: &PlayerContext) -> Result<bool, sqlx::Error>{
        let player_id = &context.player.player_id;
        let func = || sqlx::query_scalar!(
            "SELECT EXISTS(SELECT 1 FROM bot_player WHERE player_id = $1) AS \"is_bot!\"",
            player_id
        ).fetch_one(&*self.pool);
        let key = format!("player-bot:{player_id}");
        Ok(cached_response(&key, &self.background_worker.cache, 10 * 60, func).await?.result)
    }

    async fn attach_standing(
        &self, context: &PlayerContext, detail: &mut DetailedPlayer,
    ) -> WorkResult<()>{
        detail.is_bot = self.is_bot(context).await?;
        if !detail.is_bot {
            return self.attach_ranks_and_aliases(context, detail).await;
        }
        detail.rank = -1;
        detail.ranks = None;
        self.attach_aliases(context, detail).await
    }

    async fn attach_external_playtime(
        &self, context: &PlayerContext, detail: &mut DetailedPlayer,
    ) -> Result<(), sqlx::Error>{
        let external = sqlx::query_as!(DbPlayerExternalPlaytime, "
            SELECT e.source, e.external_total, e.fetched_at, e.playtime_correction,
                   REPLACE(s.external_source_url, '{player_id}', e.player_id) AS source_url
            FROM website.player_external_playtime e
            JOIN server s ON s.server_id = e.server_id
            WHERE e.player_id = $1 AND e.server_id = $2
        ", context.player.player_id, context.server.server_id).fetch_optional(&*self.pool).await?;

        if let Some(external) = external {
            detail.apply_external_playtime(external.into());
        }
        Ok(())
    }

    async fn fetch_stored_detail(
        &self, context: &PlayerContext,
    ) -> Result<Option<DbPlayerDetail>, sqlx::Error>{
        let player_id = &context.player.player_id;
        let server_id = &context.server.server_id;

        sqlx::query_as!(DbPlayerDetail, "
            SELECT
                su.player_id,
                su.player_name,
                su.created_at,
                su.associated_player_id,
                pp.tracked_playtime AS \"total_playtime?\",
                pp.casual_playtime AS \"casual_playtime?\",
                pp.tryhard_playtime AS \"tryhard_playtime?\",
                pp.mixed_playtime AS \"mixed_playtime?\",
                0::int AS rank,
                pp.category,
                NULL::TIMESTAMPTZ AS online_since,
                NULL::TIMESTAMPTZ AS last_played,
                NULL::TIMESTAMPTZ AS last_played_ended,
                NULL::interval AS last_played_duration
            FROM player su
            LEFT JOIN website.player_playtime pp
                ON pp.player_id = su.player_id AND pp.server_id = $2
            WHERE su.player_id = $1
            LIMIT 1
        ", player_id, server_id).fetch_optional(&*self.pool).await
    }

    async fn attach_ranks_and_aliases(
        &self, context: &PlayerContext, detail: &mut DetailedPlayer,
    ) -> WorkResult<()>{
        let playtime_ranks: Option<DbPlayerRank> = self.query_player_execute(context).await?;
        if let Some(playtime_ranks) = playtime_ranks {
            let mut ranks: PlayerRanks = playtime_ranks.into();
            let map_ranks: Vec<DbMapRank> = self.query_player_execute(context).await?;
            ranks.highest_map_rank = DbMapRank::best(map_ranks).map(Into::into);
            detail.ranks = Some(ranks)
        }
        self.attach_aliases(context, detail).await
    }

    async fn attach_aliases(
        &self, context: &PlayerContext, detail: &mut DetailedPlayer,
    ) -> WorkResult<()>{
        let aliases: Vec<DbPlayerAlias> = self.query_player_execute(context).await?;
        let mut aliases_filtered = vec![];
        let mut last_seen = String::from("");
        for alias in aliases{
            if alias.name != last_seen{
                last_seen = alias.name.to_string();
                aliases_filtered.push(alias);
            }
        }
        aliases_filtered.reverse();
        detail.aliases = aliases_filtered.iter_into();
        Ok(())
    }

    async fn query_global<T: Cacheable>(&self, canonical_id: &str) -> WorkResult<T>
    where PlayerGlobalQuery<T>: WorkerQuery<T, Error = sqlx::Error>,
    {
        let query = PlayerGlobalQuery::new(canonical_id, self.pool.clone(), self.background_worker.cache.clone());
        let result = self.background_worker.execute_get(query, "").await?;
        Ok(result.result)
    }

    pub async fn get_global_playtime(&self, canonical_id: &str) -> WorkResult<GlobalPlaytimeSummary> {
        let snapshot: DbGlobalPlaytimeSnapshot = self.query_global(canonical_id).await?;

        let cache = &self.background_worker.cache;
        let mut is_calculating = redis_key_exists(&cache.redis_pool, &global_lock_key(canonical_id)).await;

        if snapshot.is_outdated && !is_calculating {
            self.enqueue_global_refresh(canonical_id).await;
            is_calculating = true;
        }

        Ok(GlobalPlaytimeSummary {
            total_playtime: snapshot.total_playtime.to_f64(),
            casual_playtime: snapshot.casual_playtime.to_f64(),
            tryhard_playtime: snapshot.tryhard_playtime.to_f64(),
            category: snapshot.category,
            rank: snapshot.global_rank,
            casual_rank: snapshot.casual_rank,
            tryhard_rank: snapshot.tryhard_rank,
            total_ranked_players: self.total_ranked_players().await,
            server_count: snapshot.server_count,
            community_count: snapshot.community_count,
            is_outdated: snapshot.is_outdated,
            is_calculating,
            calculated_at: snapshot.calculated_at.map(db_to_utc),
            rank_calculated_at: snapshot.rank_calculated_at.map(db_to_utc),
        })
    }

    async fn total_ranked_players(&self) -> i64 {
        let pool = self.pool.clone();
        let func = || sqlx::query_scalar!("
            SELECT COUNT(*) FROM website.player_global_playtime
            WHERE total_playtime > INTERVAL '0' AND player_id ~ '^[0-9]+$'
        ").fetch_one(&*pool);

        cached_response("global-playtime-ranked-count", &self.background_worker.cache, HOUR * 12, func)
            .await
            .ok()
            .and_then(|cached: CachedResult<Option<i64>>| cached.result)
            .unwrap_or(0)
    }

    pub async fn invalidate_players(&self, player_ids: &[String]) {
        for player_id in player_ids {
            self.background_worker
                .drop_cached_matching(&format!("*{player_id}*"))
                .await;
        }
    }

    pub async fn enqueue_global_refresh(&self, canonical_id: &str) {
        self.background_worker.enqueue_refresh_job(RefreshJob {
            kind: JobKind::PlayerGlobalPlaytime { canonical_id: canonical_id.to_string() },
            cache_key: format!("global-playtime-refresh:{canonical_id}"),
            ttl: 0,
            priority: QueryPriority::Heavy,
            stale_key: None,
            latest_key: None,
        }).await;
    }

    pub async fn get_online_heatmap(&self, context: &PlayerContext, period: Option<TimePeriod>) -> WorkResult<Vec<PlayerOnlineHeatmap>> {
        let result: Vec<DbPlayerOnlineHeatmap> = self.query_player_or_period(context, period).await?;
        Ok(result.into_iter().map(Into::into).collect())
    }

    pub async fn get_map_pull(&self, context: &PlayerContext, period: Option<TimePeriod>) -> WorkResult<Vec<PlayerMapPull>> {
        let result: Vec<DbPlayerMapPull> = self.query_player_or_period(context, period).await?;
        Ok(result.into_iter().map(Into::into).collect())
    }

    pub async fn get_hour_of_day(&self, context: &PlayerContext, period: Option<TimePeriod>) -> WorkResult<Vec<PlayerHourDay>> {
        let result: Vec<DbPlayerHourCount> = self.query_player_or_period(context, period).await?;

        let mut to_return = vec![];
        for data in result{
            let (join, leave) = data.into();
            to_return.push(join);
            to_return.push(leave);
        }
        Ok(to_return)
    }
}

fn global_lock_key(canonical_id: &str) -> String {
    format!("lock:player_global_playtime:{canonical_id}")
}

fn global_snapshot_key(canonical_id: &str) -> String {
    format!("player-global-playtime:{canonical_id}")
}

pub(crate) async fn run_global_playtime_job(
    pool: Arc<Pool<Postgres>>,
    cache: Arc<FastCache>,
    canonical_id: &str,
) -> Result<(), sqlx::Error> {
    let lock_key = global_lock_key(canonical_id);

    let Some(lock_id) = try_redis_lock(&cache.redis_pool, &lock_key, 60 * 15).await else {
        tracing::debug!("GLOBAL PLAYTIME ALREADY CALCULATING {canonical_id}");
        return Ok(());
    };

    let background_worker = Arc::new(BackgroundWorker::new(cache.clone()));
    let result = run_global_refresh(&pool, &background_worker, &cache, canonical_id).await;

    release_redis_lock(&cache.redis_pool, &lock_key, &lock_id).await;
    tracing::debug!("GLOBAL PLAYTIME LOCK RELEASED {canonical_id}");

    result
}

async fn run_global_refresh(
    pool: &Arc<Pool<Postgres>>,
    background_worker: &Arc<BackgroundWorker>,
    cache: &Arc<FastCache>,
    canonical_id: &str,
) -> Result<(), sqlx::Error> {
    let targets = sqlx::query_as!(DbGlobalRefreshTarget, "
        WITH user_players AS (
            SELECT player_id FROM player WHERE player_id = $1 OR associated_player_id = $1
        )
        SELECT DISTINCT pss.player_id, pss.server_id
        FROM player_server_session pss
        JOIN user_players up ON up.player_id = pss.player_id
    ", canonical_id).fetch_all(&**pool).await?;

    tracing::info!("GLOBAL PLAYTIME REFRESH {canonical_id}: {} server(s)", targets.len());

    for target in targets {
        let Some(server) = get_server(pool, cache, &target.server_id).await else { continue };
        let Some(player) = get_player(pool, cache, &target.player_id).await else { continue };

        let cache_key = get_player_cache_key(pool, cache, &target.server_id, &target.player_id).await;
        let context = PlayerContext { player, server, cache_key };

        let query: PlayerBasicQuery<DbPlayerDetail> =
            PlayerBasicQuery::new(&context, pool.clone(), cache.clone());

        if let Err(e) = background_worker
            .execute_get::<DbPlayerDetail, _>(query, &context.cache_key.current)
            .await
        {
            tracing::warn!(
                "GLOBAL PLAYTIME: {} on {} failed: {e:?}", target.player_id, target.server_id
            );
        }
    }

    sqlx::query!("
        WITH user_players AS (
            SELECT player_id FROM player WHERE player_id = $1 OR associated_player_id = $1
        ),
        sums AS (
            SELECT SUM(pp.total_playtime) AS total_playtime,
                   SUM(pp.casual_playtime) AS casual_playtime,
                   SUM(pp.tryhard_playtime) AS tryhard_playtime,
                   SUM(pp.tracked_playtime) AS tracked_playtime,
                   COUNT(DISTINCT pp.server_id) AS server_count,
                   COUNT(DISTINCT s.community_id) AS community_count
            FROM website.player_playtime pp
            JOIN user_players up ON up.player_id = pp.player_id
            JOIN server s ON s.server_id = pp.server_id
        )
        INSERT INTO website.player_global_playtime(
            player_id, total_playtime, casual_playtime, tryhard_playtime, category,
            server_count, community_count, calculated_at, synced_at
        )
        SELECT $1,
               COALESCE(total_playtime, INTERVAL '0'),
               COALESCE(casual_playtime, INTERVAL '0'),
               COALESCE(tryhard_playtime, INTERVAL '0'),
               CASE
                   WHEN tracked_playtime < INTERVAL '5 hours' THEN NULL
                   WHEN EXTRACT(EPOCH FROM casual_playtime) / NULLIF(EXTRACT(EPOCH FROM tracked_playtime), 0) >= 0.6 THEN 'casual'
                   WHEN EXTRACT(EPOCH FROM tryhard_playtime) / NULLIF(EXTRACT(EPOCH FROM tracked_playtime), 0) >= 0.6 THEN 'tryhard'
                   WHEN EXTRACT(EPOCH FROM tryhard_playtime) / NULLIF(EXTRACT(EPOCH FROM tracked_playtime), 0) BETWEEN 0.4 AND 0.6 THEN 'mixed'
                   ELSE NULL
               END,
               COALESCE(server_count, 0)::INT,
               COALESCE(community_count, 0)::INT,
               CURRENT_TIMESTAMP,
               CURRENT_TIMESTAMP
        FROM sums
        ON CONFLICT (player_id) DO UPDATE
        SET total_playtime = EXCLUDED.total_playtime,
            casual_playtime = EXCLUDED.casual_playtime,
            tryhard_playtime = EXCLUDED.tryhard_playtime,
            category = EXCLUDED.category,
            server_count = EXCLUDED.server_count,
            community_count = EXCLUDED.community_count,
            calculated_at = EXCLUDED.calculated_at,
            synced_at = EXCLUDED.synced_at
    ", canonical_id).execute(&**pool).await?;

    background_worker.drop_cached(&global_snapshot_key(canonical_id)).await;

    tracing::info!("GLOBAL PLAYTIME REFRESH DONE {canonical_id}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{player_global_query, player_period_query, player_query, player_range_query, player_session_query, TEST_LONG_RANGE, TEST_PLAYER, TEST_SERVER, TEST_SESSION, TEST_SHORT_RANGE};
    use super::*;

    fn metadata<T, Q: WorkerQuery<T>>(query: &Q) -> (String, u64, QueryPriority, JobKind) {
        (query.cache_key_pattern(), query.ttl(), query.priority(), query.job_kind())
    }

    macro_rules! assert_session_scoped {
        ($query:expr, $prefix:literal, $priority:pat, $kind:pat) => {{
            let (pattern, ttl, priority, kind) = metadata(&$query);
            assert!(
                pattern.starts_with(concat!($prefix, ":")),
                "expected {pattern} to start with {}", concat!($prefix, ":"),
            );
            assert!(pattern.ends_with(":{session}"), "{pattern} is not session-scoped");
            assert!(pattern.contains(TEST_PLAYER), "{pattern} does not identify the player");
            assert!(ttl > 0, "a zero ttl would cache nothing");
            assert!(matches!(priority, $priority), "unexpected priority for {pattern}");
            assert!(matches!(kind, $kind), "job_kind does not match the query type for {pattern}");
        }};
    }

    #[tokio::test]
    async fn player_query_metadata_matches_its_type() {
        assert_session_scoped!(
            player_query::<Vec<DbPlayerSessionTime>>(),
            "player-session-v2", QueryPriority::Light, JobKind::PlayerSessionTime(_)
        );
        assert_session_scoped!(
            player_query::<Vec<DbPlayerMapPlayed>>(),
            "player-map-played", QueryPriority::Heavy, JobKind::PlayerMapPlayed(_)
        );
        assert_session_scoped!(
            player_query::<Option<DbPlayerRank>>(),
            "player-play-ranks", QueryPriority::Light, JobKind::PlayerPlaytimeRanks(_)
        );
        assert_session_scoped!(
            player_query::<Vec<DbMapRank>>(),
            "player-map-ranks-v2", QueryPriority::Light, JobKind::PlayerMapRanks(_)
        );
        assert_session_scoped!(
            player_query::<Vec<DbPlayerAlias>>(),
            "player-aliases", QueryPriority::Light, JobKind::PlayerAliases(_)
        );
        assert_session_scoped!(
            player_query::<DbPlayerDetail>(),
            "player_detail", QueryPriority::Heavy, JobKind::PlayerDetail(_)
        );
        let (pattern, ttl, priority, kind) = metadata(
            &player_query::<Option<DbGflPlayerStats>>(),
        );
        assert_eq!(pattern, format!("player-gfl-stats:{TEST_SERVER}:{TEST_PLAYER}:stats"));
        assert!(!pattern.contains("{session}"));
        assert_eq!(ttl, 120 * DAY);
        assert!(matches!(priority, QueryPriority::Light));
        assert!(matches!(kind, JobKind::PlayerLegacyStats(_)));
        assert_session_scoped!(
            player_query::<Vec<DbPlayerRegionTime>>(),
            "player-region", QueryPriority::Light, JobKind::PlayerRegionTime(_)
        );
        assert_session_scoped!(
            player_query::<Vec<DbPlayerHourCount>>(),
            "player-hour-day", QueryPriority::Light, JobKind::PlayerHourCount(_)
        );
        assert_session_scoped!(
            player_query::<Vec<DbPlayerOnlineHeatmap>>(),
            "player-online-heatmap", QueryPriority::Light, JobKind::PlayerOnlineHeatmap(_)
        );
        assert_session_scoped!(
            player_query::<Vec<DbPlayerSeen>>(),
            "player-might-friends", QueryPriority::Heavy, JobKind::PlayerMightFriends(_)
        );
        assert_session_scoped!(
            player_query::<Vec<DbPlayerMapPull>>(),
            "player-map-pull", QueryPriority::Heavy, JobKind::PlayerMapPull(_)
        );
        let (pattern, ttl, priority, kind) = metadata(
            &player_query::<Option<DbNidePlayerStats>>(),
        );
        assert_eq!(pattern, format!("player-nide-stats:{TEST_SERVER}:{TEST_PLAYER}:stats"));
        assert_eq!(ttl, HOUR);
        assert!(matches!(priority, QueryPriority::Light));
        assert!(matches!(kind, JobKind::PlayerNideStats(_)));
        let (pattern, ttl, priority, kind) = metadata(
            &player_query::<Option<DbMapeadoresPlayerStats>>(),
        );
        assert_eq!(pattern, format!("player-mapeadores-stats:{TEST_SERVER}:{TEST_PLAYER}:stats"));
        assert_eq!(ttl, HOUR);
        assert!(matches!(priority, QueryPriority::Light));
        assert!(matches!(kind, JobKind::PlayerMapeadoresStats(_)));
        let (pattern, ttl, priority, kind) = metadata(
            &player_query::<Option<DbRunawayPlayerStats>>(),
        );
        assert_eq!(pattern, format!("player-runaway-stats:{TEST_SERVER}:{TEST_PLAYER}:stats"));
        assert_eq!(ttl, HOUR);
        assert!(matches!(priority, QueryPriority::Light));
        assert!(matches!(kind, JobKind::PlayerRunawayStats(_)));
        let (pattern, ttl, priority, kind) = metadata(
            &player_query::<Option<DbSkialPlayerStats>>(),
        );
        assert_eq!(pattern, format!("player-skial-stats:{TEST_SERVER}:{TEST_PLAYER}:stats"));
        assert_eq!(ttl, HOUR);
        assert!(matches!(priority, QueryPriority::Light));
        assert!(matches!(kind, JobKind::PlayerSkialStats(_)));
    }

    macro_rules! assert_period_scoped {
        ($query:ident, $prefix:literal, $priority:pat, $kind:pat) => {{
            let closed: PlayerPeriodQuery<$query> = player_period_query(true);
            let open: PlayerPeriodQuery<$query> = player_period_query(false);
            let (closed_pattern, closed_ttl, priority, kind) = metadata(&closed);
            let (open_pattern, open_ttl, _, _) = metadata(&open);

            assert_eq!(closed_pattern, format!(concat!($prefix, ":{}:{}:2025-06"), TEST_SERVER, TEST_PLAYER));
            assert!(!closed_pattern.contains("{session}"), "a closed period cannot change per session");
            assert_eq!(open_pattern, format!(concat!($prefix, ":{}:{}:2026:{{session}}"), TEST_SERVER, TEST_PLAYER));
            assert!(closed_ttl > open_ttl, "{closed_pattern} cannot change, so it should outlive the open period");
            assert!(open_ttl > 0);
            assert!(matches!(priority, $priority), "unexpected priority for {closed_pattern}");
            assert!(matches!(kind, $kind), "job_kind does not match the query type for {closed_pattern}");
        }};
    }

    type MapPlayed = Vec<DbPlayerMapPlayed>;
    type SessionTime = Vec<DbPlayerSessionTime>;
    type HourCount = Vec<DbPlayerHourCount>;
    type OnlineHeatmap = Vec<DbPlayerOnlineHeatmap>;
    type RegionTime = Vec<DbPlayerRegionTime>;
    type PlayedWith = Vec<DbPlayerSeen>;
    type MapPull = Vec<DbPlayerMapPull>;

    #[tokio::test]
    async fn period_query_metadata_matches_its_type() {
        assert_period_scoped!(MapPlayed, "player-period-map-played", QueryPriority::Heavy, JobKind::PlayerPeriodMapPlayed(_));
        assert_period_scoped!(DbPlayerDetail, "player-period-detail", QueryPriority::Heavy, JobKind::PlayerPeriodDetail(_));
        assert_period_scoped!(SessionTime, "player-period-session-v2", QueryPriority::Light, JobKind::PlayerPeriodSessionTime(_));
        assert_period_scoped!(HourCount, "player-period-hour-day", QueryPriority::Light, JobKind::PlayerPeriodHourCount(_));
        assert_period_scoped!(OnlineHeatmap, "player-period-online-heatmap", QueryPriority::Light, JobKind::PlayerPeriodOnlineHeatmap(_));
        assert_period_scoped!(RegionTime, "player-period-region", QueryPriority::Light, JobKind::PlayerPeriodRegionTime(_));
        assert_period_scoped!(PlayedWith, "player-period-played-with-v2", QueryPriority::Heavy, JobKind::PlayerPeriodPlayedWith(_));
        assert_period_scoped!(MapPull, "player-period-map-pull", QueryPriority::Heavy, JobKind::PlayerPeriodMapPull(_));
    }

    macro_rules! assert_range_scoped {
        ($query:ident, $prefix:literal, $priority:pat) => {{
            let short: PlayerPeriodQuery<$query> = player_range_query(TEST_SHORT_RANGE);
            let (pattern, ttl, priority, _) = metadata(&short);

            assert_eq!(pattern, format!(concat!($prefix, ":{}:{}:2025-06-01..2025-06-15"), TEST_SERVER, TEST_PLAYER));
            assert_eq!(ttl, HOUR, "{pattern} is a range, so it is cached for an hour");
            assert!(matches!(priority, QueryPriority::Light), "{pattern} is a short range, so it runs light");

            let long: PlayerPeriodQuery<$query> = player_range_query(TEST_LONG_RANGE);
            let (pattern, ttl, priority, _) = metadata(&long);

            assert_eq!(ttl, HOUR, "{pattern} is a range, so it is cached for an hour");
            assert!(matches!(priority, $priority), "{pattern} is a long range, so it keeps its priority");
        }};
    }

    #[tokio::test]
    async fn a_closed_range_is_cached_for_an_hour_and_light_only_when_short() {
        assert_range_scoped!(MapPlayed, "player-period-map-played", QueryPriority::Heavy);
        assert_range_scoped!(DbPlayerDetail, "player-period-detail", QueryPriority::Heavy);
        assert_range_scoped!(SessionTime, "player-period-session-v2", QueryPriority::Light);
        assert_range_scoped!(HourCount, "player-period-hour-day", QueryPriority::Light);
        assert_range_scoped!(OnlineHeatmap, "player-period-online-heatmap", QueryPriority::Light);
        assert_range_scoped!(RegionTime, "player-period-region", QueryPriority::Light);
        assert_range_scoped!(PlayedWith, "player-period-played-with-v2", QueryPriority::Heavy);
    }

    #[tokio::test]
    async fn a_closed_period_job_has_no_session_fallbacks() {
        let query: PlayerPeriodQuery<DbPlayerDetail> = player_period_query(true);
        let (job, current_key, fallback_key) = RefreshJob::for_session(&query, TEST_SESSION, None);

        assert_eq!(current_key, format!("player-period-detail:{TEST_SERVER}:{TEST_PLAYER}:2025-06"));
        assert_eq!(job.cache_key, current_key);
        assert!(fallback_key.is_none());
        assert!(job.stale_key.is_none(), "a closed period has no older key to evict");
        assert!(job.latest_key.is_none(), "a closed period's key is already session-independent");
    }

    #[tokio::test]
    async fn an_open_period_falls_back_to_the_previous_session() {
        let query: PlayerPeriodQuery<DbPlayerDetail> = player_period_query(false);
        let (job, current_key, _) = RefreshJob::for_session(&query, TEST_SESSION, Some("older"));

        assert!(current_key.ends_with(&format!(":2026:{TEST_SESSION}")));
        assert_eq!(job.stale_key, Some(format!("player-period-detail:{TEST_SERVER}:{TEST_PLAYER}:2026:older")));
    }

    #[tokio::test]
    async fn period_keys_never_collide_with_all_time_keys() {
        let all_time = player_query::<DbPlayerDetail>().cache_key_pattern();
        for closed in [true, false] {
            let period = player_period_query::<DbPlayerDetail>(closed).cache_key_pattern();
            assert!(!period.starts_with(all_time.trim_end_matches("{session}")));
        }
    }

    fn hours(h: u64) -> Duration {
        Duration::from_secs(h * 60 * 60)
    }

    fn split(total: u64, casual: u64, tryhard: u64, mixed: u64) -> PlaytimeSplit {
        PlaytimeSplit { total: hours(total), casual: hours(casual), tryhard: hours(tryhard), mixed: hours(mixed) }
    }

    #[test]
    fn a_category_needs_five_hours() {
        assert_eq!(split(4, 4, 0, 0).category(), None);
        assert_eq!(split(5, 5, 0, 0).category().as_deref(), Some("casual"));
    }

    #[test]
    fn a_category_needs_a_sixty_percent_share() {
        assert_eq!(split(10, 6, 4, 0).category().as_deref(), Some("casual"));
        assert_eq!(split(10, 4, 6, 0).category().as_deref(), Some("tryhard"));
        assert_eq!(split(10, 2, 2, 6).category().as_deref(), Some("mixed"));
        assert_eq!(split(10, 5, 5, 0).category(), None);
    }

    fn played(map: &str, h: u64) -> DbPlayerMapPlayed {
        DbPlayerMapPlayed {
            server_id: Some(TEST_SERVER.to_string()),
            map: Some(map.to_string()),
            played: Some(hours(h).try_into().unwrap()),
        }
    }

    fn info(name: &str, casual: Option<bool>, tryhard: Option<bool>) -> (String, DbMapBriefInfo) {
        (name.to_string(), DbMapBriefInfo {
            name: name.to_string(),
            is_casual: casual,
            is_tryhard: tryhard,
            first_occurrence: OffsetDateTime::UNIX_EPOCH,
        })
    }

    #[test]
    fn playtime_is_split_by_map_flags() {
        let infos: HashMap<_, _> = [
            info("ze_casual", Some(true), None),
            info("ze_hard", None, Some(true)),
            info("ze_both", Some(true), Some(true)),
            info("ze_plain", None, None),
        ].into_iter().collect();
        let maps = vec![
            played("ze_casual", 1), played("ze_hard", 2), played("ze_both", 3),
            played("ze_plain", 4), played("ze_unknown", 5),
        ];

        assert_eq!(split_playtime(&maps, &infos), split(15, 1, 2, 3));
    }

    #[tokio::test]
    async fn the_map_played_ttl_matches_its_session_scoped_siblings() {
        let map_played = player_query::<Vec<DbPlayerMapPlayed>>().ttl();

        assert_eq!(map_played, 60 * DAY, "a session-scoped key must outlive a session");
        assert_eq!(map_played, player_query::<DbPlayerDetail>().ttl());
        assert_eq!(map_played, player_query::<Vec<DbPlayerSessionTime>>().ttl());
    }

    #[tokio::test]
    async fn the_rank_ttls_are_not_shorter_than_the_views_they_read() {
        let play_ranks = player_query::<Option<DbPlayerRank>>().ttl();
        let map_ranks = player_query::<Vec<DbMapRank>>().ttl();

        for (name, ttl) in [("player-play-ranks", play_ranks), ("player-map-ranks", map_ranks)] {
            assert!(ttl >= HOUR, "{name} re-reads a once-daily view every {ttl}s");
            assert!(ttl < DAY, "{name} must still pick up the nightly refresh");
        }
    }

    #[tokio::test]
    async fn the_per_session_key_does_not_outlive_the_per_player_ones() {
        let seen = player_session_query::<Vec<DbPlayerSeen>>().ttl();

        assert!(
            seen < player_query::<DbPlayerDetail>().ttl(),
            "a per-session key must not be retained longer than the per-player keys",
        );
    }

    #[tokio::test]
    async fn aliases_are_keyed_by_player_only() {
        let pattern = player_query::<Vec<DbPlayerAlias>>().cache_key_pattern();

        assert_eq!(pattern, format!("player-aliases:{TEST_PLAYER}:{{session}}"));
        assert!(!pattern.contains(TEST_SERVER), "alias cache is intentionally server-agnostic");
    }

    #[tokio::test]
    async fn player_seen_embeds_its_session_rather_than_a_placeholder() {
        let query = player_session_query::<Vec<DbPlayerSeen>>();
        let (pattern, ttl, priority, kind) = metadata(&query);

        assert_eq!(pattern, format!("player-seen-session:{TEST_SERVER}:{TEST_PLAYER}:{TEST_SESSION}"));
        assert!(!pattern.contains("{session}"), "the session is already substituted");
        assert!(ttl > 0);
        assert!(matches!(priority, QueryPriority::Heavy));
        assert!(matches!(kind, JobKind::PlayerSeen(_)));
    }

    #[tokio::test]
    async fn global_query_metadata_matches_its_type() {
        let (pattern, ttl, priority, kind) =
            metadata(&player_global_query::<DbGlobalPlaytimeSnapshot>());
        assert_eq!(pattern, global_snapshot_key(TEST_PLAYER));
        assert!(!pattern.contains("{session}"), "global keys are refresh-invalidated, not session-scoped");
        assert!(ttl > 0, "a zero ttl would cache nothing");
        assert!(matches!(priority, QueryPriority::Light));
        assert!(matches!(kind, JobKind::PlayerGlobalSnapshot(_)));
    }

    #[tokio::test]
    async fn player_queries_are_scoped_by_server() {
        for pattern in [
            player_query::<Vec<DbPlayerSessionTime>>().cache_key_pattern(),
            player_query::<Vec<DbPlayerMapPlayed>>().cache_key_pattern(),
            player_query::<DbPlayerDetail>().cache_key_pattern(),
            player_query::<Vec<DbPlayerRegionTime>>().cache_key_pattern(),
        ] {
            assert!(pattern.contains(TEST_SERVER), "{pattern} must not be shared across servers");
        }
    }
}
