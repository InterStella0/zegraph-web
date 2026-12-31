use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::ops::Add;
use std::time::Duration;
use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use poem::web::Data;
use poem_openapi::{param::{Path, Query}, Enum, Object, OpenApi};
use serde::{Deserialize, Deserializer};
use futures::future::join_all;
use poem::http::StatusCode;
use poem_openapi::types::{ParseFromJSON, ToJSON};
use sqlx::{Pool, Postgres};
use tokio::task;
use crate::{or_ise, require, response, AppData, FastCache};
use crate::api_models::common::*;
use crate::api_models::players::*;
use crate::api_models::radars::CountryStatistic;
use crate::core::period::{flatten_period, group_periods, DbPeriodMonth, PeriodParam, PeriodYear};
use crate::core::utils::*;
use crate::models::players::*;
use crate::models::radars::DbCountryStatistic;
use crate::models::servers::DbServer;
use crate::workers::*;
use crate::routers::ApiTags;

pub struct PlayerApi;

pub const PLAYER_DEFAULT_KEY: &str = "first-time";
pub const NIDE_SERVER_ID: &str = "7ae2ca188ebf8be21d4f42b2827153ac";
pub const COLA_BANS_SOURCE: &str = "https://bans.cola-team.es";
pub const SKIAL_PANEL_SOURCE: &str = "https://www.skial.com/panel";
pub const OTAKU_BANS_SOURCE: &str = "https://bans.otaku.tf";
pub const RSS_BANS_SOURCE: &str = "https://rsscs2.kr/bans";
/// Sources without the GFLBans info API; the scraper keeps their rows current itself.
const NO_INFO_API_SOURCES: [&str; 4] = [COLA_BANS_SOURCE, SKIAL_PANEL_SOURCE, OTAKU_BANS_SOURCE, RSS_BANS_SOURCE];

fn has_infraction_info_api(source: &str) -> bool {
    !NO_INFO_API_SOURCES.iter().any(|prefix| source.starts_with(prefix))
}
#[derive(Deserialize)]
#[allow(dead_code)]
pub struct PlayerInfractionUpdateData {
    pub id: String,
    pub admin: i64,
    pub reason: Option<String>,
    #[serde(rename = "created", deserialize_with = "timestamp_to_datetime")]
    pub infraction_time: Option<DateTime<Utc>>,
    pub flags: i64
}
pub struct InfractionCombined{
    pub new_infraction: Option<PlayerInfractionUpdateData>,
    pub old_infraction: PlayerInfraction
}
impl Into<PlayerInfraction> for InfractionCombined {
    fn into(self) -> PlayerInfraction {
        let Some(new_infraction) = self.new_infraction else {
            return self.old_infraction
        };
        PlayerInfraction{
            id: new_infraction.id,
            source: self.old_infraction.source,
            by: self.old_infraction.by,
            reason: new_infraction.reason,
            infraction_time: new_infraction.infraction_time,
            flags: new_infraction.flags,
            admin_avatar: self.old_infraction.admin_avatar,
        }
    }
}

fn timestamp_to_datetime<'de, D>(deserializer: D) -> Result<Option<DateTime<Utc>>, D::Error>
where
    D: Deserializer<'de>,
{
    let timestamp = Option::<i64>::deserialize(deserializer)?;
    Ok(timestamp.and_then(|ts| DateTime::from_timestamp(ts, 0)))
}

async fn fetch_infraction(id: &str, source: &str) -> Result<PlayerInfractionUpdateData, reqwest::Error> {
    let url = format!("{source}/api/infractions/{}/info", id);
    let response = http_client().get(url).send().await?.json().await?;
    Ok(response)
}
/// Which playtime figure to rank the players table by.
#[derive(Enum)]
enum PlayerTableMode{
    Casual,
    TryHard,
    Mixed,
    Total
}
impl Display for PlayerTableMode{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value = match self {
            PlayerTableMode::Casual => "casual",
            PlayerTableMode::TryHard => "tryhard",
            PlayerTableMode::Mixed => "mixed",
            PlayerTableMode::Total => "total",
        };
        write!(f, "{value}")
    }
}

struct PlayerExtractor{
    pub server: DbServer,
    pub player: DbPlayer,
    pub key: CacheKey
}
impl From<PlayerExtractor> for PlayerContext {
    fn from(extract: PlayerExtractor) -> Self {
        PlayerContext {
            player: extract.player,
            server: extract.server,
            cache_key: extract.key,
        }
    }
}
pub async fn get_player_cache_key(pool: &Pool<Postgres>, cache: &FastCache, server_id: &str, player_id: &str) -> CacheKey {
    let func = || sqlx::query_as!(DbPlayerSession,
            "SELECT p.player_id, p.server_id, session_id, started_at, ended_at, last_verified, COALESCE(ua.anonymized, NULL) AS is_anonymous
             FROM player_server_session p
             JOIN player target ON target.player_id=p.player_id
             JOIN server s ON s.server_id=p.server_id
             LEFT JOIN website.effective_user_anonymization ua
                    ON ua.user_id::TEXT=COALESCE(target.associated_player_id, target.player_id)
                   AND ua.community_id=s.community_id
             WHERE p.server_id=$1
             AND p.player_id=$2
             AND ended_at IS NOT NULL
             ORDER BY started_at DESC
             LIMIT 2
            ",
            server_id,
            player_id
        ).fetch_all(pool);

    let key = format!("player-last-played-new:{server_id}:{player_id}");
    let Ok(result) = cached_response(&key, &cache, 2 * 60, func).await else {
        return CacheKey {
            current: String::from(PLAYER_DEFAULT_KEY),
            previous: None
        };
    };
    let current = result.result.first()
        .and_then(|e| Some(e.session_id.clone()));
    let previous = result.result.get(1)
        .and_then(|e| Some(e.session_id.clone()));

    CacheKey {
        current: current.unwrap_or(String::from(PLAYER_DEFAULT_KEY)),
        previous
    }
}
pub async fn get_player(pool: &Pool<Postgres>, cache: &FastCache, player_id: &str) -> Option<DbPlayer>{
    let func = || sqlx::query_as!(DbPlayer,
            "SELECT player_id, player_name, created_at, associated_player_id
             FROM player
             WHERE player_id=$1
             LIMIT 1
            ",
            player_id.to_string()
        ).fetch_one(pool);

    let key = format!("player-data:{player_id}");
    match cached_response(&key, cache, 120 * DAY, func).await {
        Ok(r) => Some(r.result),
        Err(e) => {
            tracing::warn!("Failed to fetch player's data {}", e);
            None
        }
    }

}

impl PlayerExtractor {
    pub async fn new(app_data: &AppData, server: DbServer, player: DbPlayer) -> Self {
        let pool = &app_data.pool;
        let cache = &app_data.cache;
        let key = get_player_cache_key(pool, cache, &server.server_id, &player.player_id).await;
        Self{ server, player, key }
    }

}

impl<'a> poem::FromRequest<'a> for PlayerExtractor {
    async fn from_request(req: &'a poem::Request, _body: &mut poem::RequestBody) -> poem::Result<Self> {
        let server_id = req.raw_path_param("server_id")
            .ok_or_else(|| poem::Error::from_string("Invalid server_id", StatusCode::BAD_REQUEST))?;

        let player_id = req.raw_path_param("player_id")
            .ok_or_else(|| poem::Error::from_string("Invalid player_id", StatusCode::BAD_REQUEST))?;

        let data: &AppData = req.data()
            .ok_or_else(|| poem::Error::from_string("Invalid data", StatusCode::BAD_REQUEST))?;

        let Some(player) = get_player(&data.pool, &data.cache, &player_id).await else {
            return Err(poem::Error::from_string("Player not found", StatusCode::NOT_FOUND))
        };

        let Some(server) = get_server(&data.pool, &data.cache, &server_id).await else {
            return Err(poem::Error::from_string("Server not found", StatusCode::NOT_FOUND))
        };

        Ok(PlayerExtractor::new(data, server, player).await)
    }
}
/// Aggregate playtime/player/country counts for a server, over two windows.
#[derive(Object)]
struct ServerPlayersStatistic{
    all_time: PlayersStatistic,
    week1: PlayersStatistic,
}
/// Distinct countries seen among a server's players.
#[derive(Object)]
struct ServerCountriesStatistics{
    countries: Vec<CountryStatistic>
}

/// The player's country code, unless they hide their location or anonymize themselves in any
/// community and the viewer isn't them. The country is one value across every community, so hiding
/// it in one hides it everywhere.
async fn visible_country(app: &AppData, player_id: &str, viewer_id: Option<i64>) -> Option<String> {
    let row = sqlx::query!(
        // A name-only alias has no location of its own, so it falls back to its Steam account's.
        r#"SELECT
            COALESCE(p.location_code->>'country', canonical.location_code->>'country') AS country,
            COALESCE(p.associated_player_id, p.player_id) AS "canonical_id!",
            EXISTS (
                SELECT 1 FROM website.effective_user_anonymization ua
                WHERE ua.user_id::TEXT = COALESCE(p.associated_player_id, p.player_id)
                  AND (ua.hide_location OR ua.anonymized)
            ) AS "hidden!"
         FROM player p
         LEFT JOIN player canonical ON canonical.player_id = p.associated_player_id
         WHERE p.player_id = $1"#,
        player_id
    ).fetch_optional(&*app.pool).await.unwrap_or_else(|e| {
        tracing::error!("Failed to read the country of {player_id}: {e}");
        None
    })?;
    let is_owner = viewer_id.is_some_and(|id| id.to_string() == row.canonical_id);
    if row.hidden && !is_owner { None } else { row.country }
}

/// Profile pictures are not tied to a community, so anyone anonymized in any community gets none,
/// except for superusers and the player themself.
async fn hidden_pfp_ids(app: &AppData, viewer_id: Option<i64>, ids: &[String]) -> HashSet<String> {
    let Ok(anonymized) = anonymized_player_ids(app, None, ids).await else {
        return ids.iter().cloned().collect();
    };
    if anonymized.is_empty() {
        return anonymized;
    }
    let anonymizer = BriefAnonymizer::global(app, viewer_id).await;
    if anonymizer.reveals_all() {
        return HashSet::new();
    }
    let own: HashSet<String> = anonymizer.viewer_player_ids().into_iter().collect();
    anonymized.into_iter().filter(|id| !own.contains(id)).collect()
}

fn handle_worker_player_result<T>(result: WorkResult<T>) -> Response<T>
    where T: ParseFromJSON + ToJSON + Send + Sync{
    handle_worker_result(result, "Not Found")
}

#[OpenApi(tag = "ApiTags::Players")]
impl PlayerApi{
    /// Distinct countries a server's players are located in, with player counts. Cached for 1 day.
    #[oai(path="/servers/:server_id/players/countries", method="get")]
    async fn get_players_stats_countries(
        &self, Data(app): Data<&AppData>, ServerExtractor(server): ServerExtractor
    ) -> Response<ServerCountriesStatistics>{
        let func = || sqlx::query_as!(DbCountryStatistic, "
            WITH deduplicated_countries AS (
                SELECT
                    \"ISO_A2_EH\" AS country_code,
                    MIN(\"NAME\") AS country_name
                FROM layers.countries_fixed
                GROUP BY \"ISO_A2_EH\"
            ), countries_counted AS (
                SELECT
                    location_code->>'country' as country,
                    COUNT(*) as player_count
                FROM player p
                WHERE location_code IS NOT NULL
                    AND EXISTS (
                        SELECT 1
                        FROM player_server_session pss
                        WHERE pss.player_id = p.player_id
                            AND pss.server_id = $1
                    )
                GROUP BY location_code->>'country'
            )
            SELECT
                country AS country_code,
                dc.country_name country_name,
                player_count AS players_per_country,
                0::bigint total_players
            FROM countries_counted
            JOIN deduplicated_countries dc
            ON country_code=country
            ORDER BY players_per_country DESC
        ", server.server_id).fetch_all(&*app.pool);

        let key = format!("players_statistics_countries:{}", server.server_id);
        let Ok(result) = cached_response(&key, &*app.cache, DAY, func).await else {
            return response!(ok ServerCountriesStatistics{
                countries: vec![]
            })
        };

        response!(ok ServerCountriesStatistics{
            countries: result.result.iter_into()
        })
    }
    /// Total playtime, player count and country count for a server, both all-time and this week.
    ///
    /// All-time figures include playtime and players reported by the server itself (`external_stats`).
    ///
    /// Cached for 1 day.
    #[oai(path = "/servers/:server_id/players/stats", method = "get", operation_id = "get_server_stats", tag = "ApiTags::Mcp")]
    async fn get_players_stats(
        &self, Data(app): Data<&AppData>, ServerExtractor(server): ServerExtractor
    ) -> Response<ServerPlayersStatistic>{
        let cache = app.cache.clone();
        let calculate = async |all_time: bool| {
            let func = || sqlx::query_as!(DbPlayersStatistic, "
                WITH sessions AS (
                    SELECT pss.player_id, SUM(COALESCE(pss.ended_at, CURRENT_TIMESTAMP) - pss.started_at) AS playtime
                    FROM player_server_session pss
                    WHERE pss.server_id = $1 AND ($2 OR pss.started_at > (CURRENT_DATE - EXTRACT(DOW FROM CURRENT_DATE)::int)::timestamp)
                    GROUP BY pss.player_id
                ), external AS (
                    SELECT e.player_id, e.playtime_correction
                    FROM website.player_external_playtime e
                    WHERE e.server_id = $1 AND $2
                ), known AS (
                    SELECT player_id FROM sessions
                    UNION
                    SELECT player_id FROM external
                )
                SELECT
                    COALESCE((SELECT SUM(playtime) FROM sessions), INTERVAL '0')
                        + COALESCE((SELECT SUM(playtime_correction) FROM external), INTERVAL '0') AS total_cum_playtime,
                    (SELECT COUNT(*) FROM known) AS total_players,
                    (SELECT COUNT(DISTINCT p.location_code->>'country') FROM known k JOIN player p ON p.player_id = k.player_id) AS countries
            ", server.server_id, all_time).fetch_one(&*app.pool);
            let key = format!("players_statistics:{}:{}", server.server_id, all_time);
            cached_response(&key, &*cache, DAY, func).await
        };

        let default_value = PlayersStatistic {
            total_cum_playtime: 0.0,
            total_players: 0,
            countries: 0,
        };
        let all_time: Option<PlayersStatistic> = match calculate(true).await{
            Ok(e) => Some(e.result.into()),
            Err(_) => None
        };
        let week1: Option<PlayersStatistic> = match calculate(false).await{
            Ok(e) => Some(e.result.into()),
            Err(_) => None
        };
        let stats = ServerPlayersStatistic{
            all_time: all_time.unwrap_or(default_value.clone()),
            week1: week1.unwrap_or(default_value)
        };

        response!(ok stats)
    }
    /// Search players on a server by name, for autocomplete.
    ///
    /// `player_name` must be at least 3 characters. Matches the requester's own player ID first,
    /// then substring name matches (case-insensitive), up to 20 results. Anonymized players show
    /// as "Anonymous" unless the requester is that player, a superuser, or a community admin.
    /// Bots are included and flagged with `is_bot`.
    #[oai(path = "/servers/:server_id/players/autocomplete", method = "get", operation_id = "search_players", tag = "ApiTags::Mcp")]
    async fn get_players_autocomplete(
        &self, data: Data<&AppData>, ServerExtractor(server): ServerExtractor, Query(player_name): Query<String>,
        OptionalTokenBearer(user_token): OptionalTokenBearer,
    ) -> Response<Vec<SearchPlayer>>{
        let user_id = user_token.as_ref().map(|t| t.id);
        let player_name = player_name.trim();
        if player_name.len() < 3 {
            return response!(ok vec![])
        }
        let escaped = player_name
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let Ok(result) = sqlx::query_as!(DbPlayerAnonymized, r#"
            WITH server_community AS (
                SELECT community_id FROM server WHERE server_id = $3
            ),
            user_perms AS (
                SELECT
                    COALESCE(website.is_superuser($4), FALSE) AS is_superuser,
                    COALESCE(website.is_community_admin($4, (SELECT community_id FROM server_community)), FALSE) AS is_community_admin
                WHERE $4 IS NOT NULL
            ),
            matched_players AS (
                SELECT spn.player_id, spn.player_name,
                       COALESCE(p.associated_player_id, p.player_id) AS canonical_player_id,
                       website.is_player_anonymized(spn.player_id, (SELECT community_id FROM server_community)) AS is_anonymous,
                       EXISTS(SELECT 1 FROM bot_player b WHERE b.player_id = spn.player_id) AS is_bot,
                       CASE WHEN spn.player_id = $2 THEN 0 ELSE 1 END AS id_rank,
                       NULLIF(STRPOS(LOWER(spn.player_name), LOWER($2)), 0) AS name_rank
                FROM server_player_names spn
                JOIN player p ON p.player_id = spn.player_id
                WHERE spn.server_id = $3
                  AND (spn.player_id = $2 OR LOWER(spn.player_name) LIKE $1)
            )
            SELECT
                a.player_id AS "player_id!",
                CASE
                    WHEN a.is_anonymous = TRUE
                         AND $4::TEXT IS DISTINCT FROM a.canonical_player_id
                         AND NOT COALESCE((SELECT is_superuser FROM user_perms), FALSE)
                         AND NOT COALESCE((SELECT is_community_admin FROM user_perms), FALSE)
                    THEN 'Anonymous'
                    ELSE a.player_name
                END AS "player_name!",
                CASE
                    WHEN a.is_anonymous = TRUE
                         AND $4::TEXT IS DISTINCT FROM a.canonical_player_id
                         AND NOT COALESCE((SELECT is_superuser FROM user_perms), FALSE)
                         AND NOT COALESCE((SELECT is_community_admin FROM user_perms), FALSE)
                    THEN TRUE
                    ELSE FALSE
                END AS "is_anonymous!",
                COALESCE(a.is_anonymous, FALSE) AS "hidden_from_others!",
                a.is_bot AS "is_bot!"
            FROM matched_players a
            WHERE NOT a.is_anonymous
               OR $4::TEXT = a.canonical_player_id
               OR COALESCE((SELECT is_superuser FROM user_perms), FALSE)
               OR COALESCE((SELECT is_community_admin FROM user_perms), FALSE)
            ORDER BY a.id_rank ASC, a.name_rank ASC NULLS LAST
            LIMIT 20;
        "#, format!("%{}%", escaped.to_lowercase()), player_name, server.server_id, user_id
        ).fetch_all(&*data.pool.clone()).await else {
            return response!(ok vec![])
        };

        let value: Vec<SearchPlayer> = result.iter_into();
        let filtered: Vec<SearchPlayer> = value.into_iter()
            .filter(|v| !(v.is_anonymous && v.name == "Anonymous"))
            .collect::<Vec<_>>();
        response!(ok filtered)
    }
    /// Paginated, ranked player leaderboard for a server.
    ///
    /// `mode` selects which playtime figure to sort/rank by (`Casual`, `TryHard`, `Mixed`,
    /// `Total`). `player_name` (minimum 2 characters) filters to matching players instead of
    /// paginating the full leaderboard; pages are 5 players each. Anonymized players show as
    /// "Anonymous" unless the requester is that player, a superuser, or a community admin.
    /// Bots are left out of the leaderboard and only appear in a `player_name` search, flagged
    /// with `is_bot` and unranked.
    #[oai(path = "/servers/:server_id/players/table", method = "get", operation_id = "get_player_leaderboard", tag = "ApiTags::Mcp")]
    async fn get_players_table(
        &self, data: Data<&AppData>, ServerExtractor(server): ServerExtractor,
        Query(player_name): Query<Option<String>>, Query(page): Query<usize>, Query(mode): Query<PlayerTableMode>,
        OptionalTokenBearer(user_token): OptionalTokenBearer,
    ) -> Response<PlayersTableRanked>{
        let pagination = 5;
        let paging = page as i64 * pagination;
        let user_id = user_token.as_ref().map(|t| t.id);
        let is_searching = player_name.is_some();
        let result = match player_name {
            Some(player_name) => {
                let player_name = player_name.trim();
                if player_name.is_empty() || player_name.len() < 2{
                    return response!(ok PlayersTableRanked{ players: vec![], total_players: 0 })
                }
                let player_name_clean = player_name;
                let escaped = player_name
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_");
                let player_name = format!("%{}%", escaped.to_lowercase());
                sqlx::query_as!(DbPlayerTable, r#"
                    WITH server_community AS (
                        SELECT community_id FROM server WHERE server_id = $4
                    ),
                    user_perms AS (
                        SELECT
                            COALESCE(website.is_superuser($7), FALSE) AS is_superuser,
                            COALESCE(website.is_community_admin($7, (SELECT community_id FROM server_community)), FALSE) AS is_community_admin
                        WHERE $7 IS NOT NULL
                    ),
                    bot_ranks AS MATERIALIZED (
                        SELECT CASE
                            WHEN $5='casual' THEN br.casual_rank
                            WHEN $5='tryhard' THEN br.tryhard_rank
                            WHEN $5='mixed' THEN br.mixed_rank
                            ELSE br.playtime_rank
                        END AS rank
                        FROM website.player_playtime_ranks br
                        JOIN bot_player b ON b.player_id = br.player_id
                        WHERE br.server_id = $4
                    )
                    SELECT
                        COUNT(*) OVER() AS total_players,
                        CASE
                            WHEN pb.player_id IS NOT NULL THEN NULL
                            ELSE mr.rank - (SELECT COUNT(*) FROM bot_ranks br WHERE br.rank < mr.rank)
                        END AS ranked,
                        spn.player_id AS "player_id!",
                        spn.player_name AS "player_name",
                        COALESCE(pp.total_playtime, INTERVAL '0') AS "total_playtime!",
                        COALESCE(pp.casual_playtime, INTERVAL '0') AS "casual_playtime!",
                        COALESCE(pp.tryhard_playtime, INTERVAL '0') AS "tryhard_playtime!",
                        COALESCE(pp.mixed_playtime, INTERVAL '0') AS "mixed_playtime!",
                        FALSE AS "is_anonymous!",
                        FALSE AS "hidden_from_others!",
                        pb.player_id IS NOT NULL AS "is_bot!"
                    FROM server_player_names spn
                    JOIN player target ON target.player_id = spn.player_id
                    LEFT JOIN website.player_playtime pp ON pp.server_id=spn.server_id AND pp.player_id=spn.player_id
                    LEFT JOIN website.player_playtime_ranks ppr ON ppr.server_id=spn.server_id AND ppr.player_id=spn.player_id
                    CROSS JOIN LATERAL (SELECT CASE
                        WHEN $5='casual' THEN ppr.casual_rank
                        WHEN $5='tryhard' THEN ppr.tryhard_rank
                        WHEN $5='mixed' THEN ppr.mixed_rank
                        ELSE ppr.playtime_rank
                    END AS rank) mr
                    LEFT JOIN bot_player pb ON pb.player_id=spn.player_id
                    WHERE spn.server_id=$4 AND (spn.player_id=$6 OR LOWER(spn.player_name) LIKE $1)
                      AND (
                          NOT website.is_player_anonymized(spn.player_id, (SELECT community_id FROM server_community))
                          OR $7::TEXT = COALESCE(target.associated_player_id, target.player_id)
                          OR COALESCE((SELECT is_superuser FROM user_perms), FALSE)
                          OR COALESCE((SELECT is_community_admin FROM user_perms), FALSE)
                      )
                    ORDER BY
                         CASE
                            WHEN $5='total' THEN COALESCE(pp.total_playtime, INTERVAL '0')
                            WHEN $5='casual' THEN COALESCE(pp.casual_playtime, INTERVAL '0')
                            WHEN $5='tryhard' THEN COALESCE(pp.tryhard_playtime, INTERVAL '0')
                            WHEN $5='mixed' THEN COALESCE(pp.mixed_playtime, INTERVAL '0')
                            ELSE COALESCE(pp.total_playtime, INTERVAL '0')
                        END DESC, spn.player_id
                    LIMIT $3 OFFSET $2;
                "#, player_name, paging, pagination, server.server_id, mode.to_string(), player_name_clean, user_id)
                    .fetch_all(&*data.pool.clone())
                    .await
            },
            None => {
                sqlx::query_as!(DbPlayerTable, r#"
                    WITH server_community AS (
                        SELECT community_id FROM server WHERE server_id = $3
                    ),
                    user_perms AS (
                        SELECT
                            COALESCE(website.is_superuser($5), FALSE) AS is_superuser,
                            COALESCE(website.is_community_admin($5, (SELECT community_id FROM server_community)), FALSE) AS is_community_admin
                        WHERE $5 IS NOT NULL
                    ),
                    bot_ranks AS MATERIALIZED (
                        SELECT CASE
                            WHEN $4='casual' THEN br.casual_rank
                            WHEN $4='tryhard' THEN br.tryhard_rank
                            WHEN $4='mixed' THEN br.mixed_rank
                            ELSE br.playtime_rank
                        END AS rank
                        FROM website.player_playtime_ranks br
                        JOIN bot_player b ON b.player_id = br.player_id
                        WHERE br.server_id = $3
                    )
                    SELECT
                        COUNT(*) OVER() AS total_players,
                        mr.rank - (SELECT COUNT(*) FROM bot_ranks br WHERE br.rank < mr.rank) AS ranked,
                        spn.player_id AS "player_id!",
                        spn.player_name AS "player_name",
                        COALESCE(pp.total_playtime, INTERVAL '0') AS "total_playtime!",
                        COALESCE(pp.casual_playtime, INTERVAL '0') AS "casual_playtime!",
                        COALESCE(pp.tryhard_playtime, INTERVAL '0') AS "tryhard_playtime!",
                        COALESCE(pp.mixed_playtime, INTERVAL '0') AS "mixed_playtime!",
                        FALSE AS "is_anonymous!",
                        FALSE AS "hidden_from_others!",
                        FALSE AS "is_bot!"
                    FROM server_player_names spn
                    JOIN player target ON target.player_id = spn.player_id
                    LEFT JOIN website.player_playtime pp ON pp.server_id=spn.server_id AND pp.player_id=spn.player_id
                    LEFT JOIN website.player_playtime_ranks ppr ON ppr.server_id=spn.server_id AND ppr.player_id=spn.player_id
                    CROSS JOIN LATERAL (SELECT CASE
                        WHEN $4='casual' THEN ppr.casual_rank
                        WHEN $4='tryhard' THEN ppr.tryhard_rank
                        WHEN $4='mixed' THEN ppr.mixed_rank
                        ELSE ppr.playtime_rank
                    END AS rank) mr
                    WHERE spn.server_id=$3
                      AND NOT EXISTS (SELECT 1 FROM bot_player b WHERE b.player_id = spn.player_id)
                    ORDER BY
                         CASE
                            WHEN $4='total' THEN COALESCE(pp.total_playtime, INTERVAL '0')
                            WHEN $4='casual' THEN COALESCE(pp.casual_playtime, INTERVAL '0')
                            WHEN $4='tryhard' THEN COALESCE(pp.tryhard_playtime, INTERVAL '0')
                            WHEN $4='mixed' THEN COALESCE(pp.mixed_playtime, INTERVAL '0')
                            ELSE COALESCE(pp.total_playtime, INTERVAL '0')
                        END DESC, spn.player_id
                    LIMIT $2 OFFSET $1;
                "#, paging, pagination, server.server_id, mode.to_string(), user_id)
                    .fetch_all(&*data.pool.clone())
                    .await
            }
        };
        let resulted = or_ise!(result);
        let total_player_count = resulted
            .first()
            .and_then(|e| e.total_players)
            .unwrap_or_default();
        let mut value: Vec<PlayerTableRank> = resulted.iter_into();
        let anonymizer = BriefAnonymizer::new(data.0, &server.server_id, user_id).await;
        if is_searching {
            or_ise!(anonymizer.retain_visible(data.0, &mut value).await);
        } else {
            or_ise!(anonymizer.apply(data.0, &mut value).await);
        }

        response!(ok PlayersTableRanked {
            total_players: total_player_count,
            players: value
        })
    }
    /// Stats the game server itself publishes about a player, tagged by `source`.
    ///
    /// `gfl` is the legacy GFL CS:GO leaderboard (cached for 120 days), `nide` is NiDE's
    /// leaderboard, `mapeadores` is Mapeadores' VIP playtime leaderboard, `runaway` is the
    /// runawaytr.com profile points from Runaway's non-ZE modes and `skial` is stats.skial.com's
    /// Zombie Escape stats, combined across Skial's NA and EU servers (all four cached for an hour).
    /// 404s for every other server, and for players the source has no row for.
    #[oai(path="/servers/:server_id/players/:player_id/external_stats", method="get")]
    async fn get_external_stats(&self, Data(app): Data<&AppData>, extract: PlayerExtractor, OptionalAnonymousTokenBearer(user_token): OptionalAnonymousTokenBearer) -> Response<PlayerExternalStats>{
        let Some(source) = ExternalStatsSource::for_server(&extract.server.server_id) else {
            return response!(err "Server does not have this stats", ErrorCode::NotFound)
        };
        let player_id = extract.player.player_id.clone();
        let context = PlayerContext::from(extract);
        let mut stats = match app.player_worker.get_external_stats(&context, source).await {
            Ok(stats) => stats,
            Err(e) => return handle_worker_player_result(Err(e)),
        };
        if let PlayerExternalStats::Nide(nide) = &mut stats {
            let viewer_id = user_token.as_ref().map(|t| t.user_id());
            if visible_country(app, &player_id, viewer_id).await.is_none() {
                nide.country = None;
                nide.country_code = None;
            }
        }
        response!(ok stats)
    }
    /// Players currently connected to a server.
    ///
    /// A session counts as "currently connected" if it was verified within the last 20 minutes.
    /// Bots are left out. Anonymized players show as "Anonymous" unless the requester is that player, a superuser,
    /// or a community admin.
    #[oai(path = "/servers/:server_id/players/playing", method = "get", operation_id = "list_online_players", tag = "ApiTags::Mcp")]
    async fn get_players_playing(&self, Data(app): Data<&AppData>, ServerExtractor(server): ServerExtractor, OptionalTokenBearer(user_token): OptionalTokenBearer) -> Response<Vec<PlayerDetailSession>>{
        let pool = &*app.pool.clone();
        let cache = &app.cache;
        let server_id = server.server_id.clone();

        let func = || sqlx::query_as!(DbPlayerDetailSession, r#"
            SELECT
                pss.session_id AS "session_id!",
                pss.server_id AS "server_id!",
                p.player_name AS "player_name",
                pss.player_id AS "player_id!",
                pss.started_at,
                pss.ended_at,
                COALESCE(ua.anonymized, FALSE) AS "is_anonymous!",
                COALESCE(ua.anonymized, FALSE) AS "hidden_from_others!"
            FROM player_server_session pss
            JOIN player p ON p.player_id = pss.player_id
            JOIN server s ON s.server_id = pss.server_id
            LEFT JOIN website.effective_user_anonymization ua
                   ON ua.user_id::TEXT = COALESCE(p.associated_player_id, p.player_id)
                  AND ua.community_id = s.community_id
            WHERE pss.server_id = $1 AND pss.ended_at IS NULL AND (CURRENT_TIMESTAMP - pss.last_verified) < INTERVAL '20 minutes'
              AND NOT EXISTS (SELECT 1 FROM bot_player b WHERE b.player_id = pss.player_id)
            ORDER BY pss.started_at
        "#, server_id).fetch_all(pool);

        let key = format!("players-playing:{server_id}");
        let rows = or_ise!(cached_response(&key, cache, 20, func).await);

        let mut players: Vec<PlayerDetailSession> = rows.result.iter_into();
        let anonymizer = BriefAnonymizer::new(app, &server.server_id, user_token.as_ref().map(|t| t.id)).await;
        or_ise!(anonymizer.apply(app, &mut players).await);
        response!(ok players)
    }
    /// A player's most recent session on a server, or null if they have none there. Cached for 2 minutes.
    #[oai(path="/servers/:server_id/players/:player_id/playing", method="get")]
    async fn get_last_playing(&self, Data(app): Data<&AppData>, extract: PlayerExtractor, OptionalAnonymousTokenBearer(_user_token): OptionalAnonymousTokenBearer) -> Response<Option<PlayerSession>>{
        let pool = &*app.pool.clone();
        let redis_pool = &app.cache;
        let player_id = extract.player.player_id;
        let server_id = extract.server.server_id;
        let func = || sqlx::query_as!(DbPlayerSession, "
            WITH server_community AS (
                SELECT community_id FROM server WHERE server_id = $1
            )
            SELECT session_id, server_id, p.player_id, started_at, ended_at, last_verified, COALESCE(ua.anonymized, NULL) AS is_anonymous
            FROM player_server_session p
            JOIN player target ON target.player_id = p.player_id
            CROSS JOIN server_community sc
            LEFT JOIN website.effective_user_anonymization ua
                   ON ua.user_id::TEXT = COALESCE(target.associated_player_id, target.player_id)
                  AND ua.community_id = sc.community_id
            WHERE server_id=$1 AND p.player_id=$2
            ORDER BY started_at DESC
            LIMIT 1
        ", server_id, player_id).fetch_optional(pool);

        let key = format!("player-playing:{server_id}:{player_id}");
        let result = or_ise!(cached_response(&key, redis_pool, 2 * 60, func).await);

        response!(ok result.result.map(Into::into))
    }
    /// A player's hours on a server per UTC day. Sessions crossing midnight are split between the
    /// days. Backed by `PlayerWorker`'s cache.
    ///
    /// `period` narrows the figures to one UTC calendar year (`YYYY`), month (`YYYY-MM`) or
    /// inclusive range of days (`YYYY-MM-DD..YYYY-MM-DD`); `all` or no value is all-time. A period
    /// is calculated on request and only cached, so its first request may report that it is still
    /// calculating.
    #[oai(path = "/servers/:server_id/players/:player_id/graph/sessions", method = "get", operation_id = "get_player_sessions_graph", tag = "ApiTags::Mcp")]
    async fn get_player_sessions(
        &self,
        Data(app): Data<&AppData>,
        Query(period): Query<Option<PeriodParam>>,
        extract: PlayerExtractor,
        OptionalAnonymousTokenBearer(_user_token): OptionalAnonymousTokenBearer,
    ) -> Response<Vec<PlayerSessionTime>> {
        let context = PlayerContext::from(extract);
        handle_worker_player_result(app.player_worker.get_player_sessions(&context, flatten_period(period)).await)
    }
    /// A player's playtime broken down by hour of day. Backed by `PlayerWorker`'s cache.
    ///
    /// With a `period` (`YYYY`, `YYYY-MM` or an inclusive `YYYY-MM-DD..YYYY-MM-DD` range, UTC),
    /// joins are counted for sessions starting in it and leaves for sessions ending in it. Periods
    /// are calculated on request and only cached.
    ///
    /// Requires login.
    #[oai(path="/servers/:server_id/players/:player_id/hours_of_day", method="get")]
    async fn get_hours_of_day_player(&self, Data(app): Data<&AppData>, _auth: RequiredAnonymousTokenBearer, Query(period): Query<Option<PeriodParam>>, extract: PlayerExtractor) -> Response<Vec<PlayerHourDay>>{
        let context = PlayerContext::from(extract);
        handle_worker_player_result(app.player_worker.get_hour_of_day(&context, flatten_period(period)).await)
    }

    /// Maps that bring a player online: maps they join within the first five minutes of more often
    /// than they do for an average map. Backed by `PlayerWorker`'s cache.
    ///
    /// A join counts when it lands within five minutes of the running map starting; reconnects
    /// (less than 15 minutes after the previous session ended) are ignored. A map's `chances` are
    /// its starts while the player was offline. Only maps with at least 3 early joins and a rate
    /// at least 1.5x the player's usual are returned, top 12 by `lift`. With a `period` (`YYYY`,
    /// `YYYY-MM` or an inclusive `YYYY-MM-DD..YYYY-MM-DD` range, UTC) only joins and map starts in
    /// it count; periods are calculated on request and only cached.
    ///
    /// Requires login.
    #[oai(path="/servers/:server_id/players/:player_id/map_pull", method="get")]
    async fn get_map_pull_player(&self, Data(app): Data<&AppData>, _auth: RequiredAnonymousTokenBearer, Query(period): Query<Option<PeriodParam>>, extract: PlayerExtractor) -> Response<Vec<PlayerMapPull>>{
        let context = PlayerContext::from(extract);
        handle_worker_player_result(app.player_worker.get_map_pull(&context, flatten_period(period)).await)
    }

    /// A player's online activity heatmap (by day/hour). Backed by `PlayerWorker`'s cache.
    ///
    /// `period` narrows the figures to one UTC calendar year (`YYYY`), month (`YYYY-MM`) or
    /// inclusive range of days (`YYYY-MM-DD..YYYY-MM-DD`); `all` or no value is all-time. A period
    /// is calculated on request and only cached, so its first request may report that it is still
    /// calculating.
    ///
    /// Requires login.
    #[oai(path="/servers/:server_id/players/:player_id/online_heatmap", method="get")]
    async fn get_online_heatmap_player(&self, Data(app): Data<&AppData>, _auth: RequiredAnonymousTokenBearer, Query(period): Query<Option<PeriodParam>>, extract: PlayerExtractor) -> Response<Vec<PlayerOnlineHeatmap>>{
        let context = PlayerContext::from(extract);
        handle_worker_player_result(app.player_worker.get_online_heatmap(&context, flatten_period(period)).await)
    }
    /// Paginated list of a player's sessions on a server within a day.
    ///
    /// `datetime` selects which day to list. Without it, `period` (`YYYY`, `YYYY-MM` or an
    /// inclusive `YYYY-MM-DD..YYYY-MM-DD` range, UTC) lists the sessions that started in that year,
    /// month or range; with neither, everything from 2024-02-01 to now. `page` paginates in pages
    /// of 10. Without login only the first 90 rows (pages 0-8) of any listing can be read.
    #[oai(path = "/servers/:server_id/players/:player_id/sessions", method = "get", operation_id = "get_player_sessions", tag = "ApiTags::Mcp")]
    async fn get_list_sessions(
        &self, Data(app): Data<&AppData>, Query(period): Query<Option<PeriodParam>>,
        extract: PlayerExtractor, Query(page): Query<usize>,
        Query(datetime): Query<Option<DateTime<Utc>>>,
        OptionalAnonymousTokenBearer(user_token): OptionalAnonymousTokenBearer,
    ) -> Response<PlayerSessionPage>{
        let pagination = 10;
        let offset = pagination * page as i64;
        require!(
            user_token.is_some() || offset < ANONYMOUS_SESSION_ROWS,
            "Log in to see sessions beyond the newest 90.", ErrorCode::Forbidden
        );
        let (start, end) = match (datetime, flatten_period(period)){
            (Some(date), _) => {
                let end_date = date.clone();
                (date, end_date.add(TimeDelta::days(1)))
            },
            (None, Some(period)) => (period.start(), period.end()),
            (None, None) => {
                let start_date = Utc.with_ymd_and_hms(2024, 2, 1, 0, 0, 0).unwrap();
                (start_date, Utc::now())
            }
        };
        let (start, end) = (start.to_db_time(), end.to_db_time());
        let Ok(result) = sqlx::query_as!(DbPlayerSessionPage,
            "WITH pss AS (
                SELECT * FROM player_server_session
                WHERE server_id=$1 AND player_id=$2
            )
            SELECT *, COUNT(session_id) OVER() AS total_rows
            FROM pss
            WHERE started_at >= $5 AND started_at < $6
            ORDER BY started_at DESC
            LIMIT $3
            OFFSET $4",
            extract.server.server_id, extract.player.player_id, pagination, offset, start, end
        ).fetch_all(&*app.pool).await else {
            return response!(err "Player does not have sessions in this server.", ErrorCode::BadRequest);
        };
        let total_rows = result.first().and_then(|e| e.total_rows).unwrap_or_default();
        let total_pages = total_rows / pagination;
        response!(ok PlayerSessionPage{
            total_pages, rows: result.iter_into()
        })
    }
    /// Details of a single player session by its ID.
    #[oai(path="/servers/:server_id/players/:player_id/sessions/:session_id/info", method="get")]
    async fn get_session_info(
        &self, Data(app): Data<&AppData>, extract: PlayerExtractor, Path(session_id): Path<String>,
        OptionalAnonymousTokenBearer(_user_token): OptionalAnonymousTokenBearer,
    ) -> Response<PlayerSession>{
        let Ok(result) = sqlx::query_as!(DbPlayerSession,
            "SELECT p.player_id, p.server_id, session_id, started_at, ended_at, last_verified, COALESCE(ua.anonymized, NULL) AS is_anonymous
             FROM player_server_session p
             JOIN player target ON target.player_id=p.player_id
             JOIN server s ON s.server_id=p.server_id
             LEFT JOIN website.effective_user_anonymization ua
                    ON ua.user_id::TEXT=COALESCE(target.associated_player_id, target.player_id)
                   AND ua.community_id=s.community_id
                WHERE p.server_id=$1 AND p.player_id=$2 AND session_id=$3::Text::uuid",
            extract.server.server_id, extract.player.player_id, session_id
        ).fetch_one(&*app.pool).await else {
            return response!(err "This session does not exist.", ErrorCode::NotFound);
        };
        response!(ok result.into())
    }
    /// Maps played (and any match outcomes) during a single player session.
    ///
    /// The match outcomes (`match_data`) are login-only: without a valid token (missing, expired or
    /// otherwise invalid) every map comes back with an empty `match_data` and `match_data_hidden`
    /// set, so clients can tell "log in to see this" apart from "no rounds were recorded".
    #[oai(path="/servers/:server_id/players/:player_id/sessions/:session_id/maps", method="get")]
    async fn get_session_server_graph(
        &self, Data(app): Data<&AppData>, extract: PlayerExtractor, Path(session_id): Path<String>,
        OptionalAnonymousTokenBearer(user_token): OptionalAnonymousTokenBearer,
    ) -> Response<Vec<PlayerSessionMapPlayed>>{
        require!(is_session_id(&session_id), "This session does not exist.", ErrorCode::NotFound);
        let map_played = match sqlx::query_as!(DbPlayerSessionMapPlayed,
            "WITH data_session AS (
                SELECT player_id, server_id, started_at, COALESCE(ended_at,current_timestamp) ended_at
                FROM player_server_session
                WHERE server_id=$1 AND player_id=$2 AND session_id=$3::TEXT::uuid
                LIMIT 1
            ), smp AS (
                SELECT time_id, server_id, started_at, COALESCE(ended_at, current_timestamp) ended_at, map, player_count
                FROM public.server_map_played
                WHERE started_at < (SELECT ended_at FROM data_session)
                    AND COALESCE(ended_at, current_timestamp) > (SELECT started_at FROM data_session)
                    AND server_id=$1
            )
            SELECT
            smp.time_id, smp.server_id, smp.map, smp.player_count, smp.started_at,
            COALESCE(smp.ended_at, NULL) ended_at,
            COALESCE(md.zombie_score, NULL) zombie_score, COALESCE(md.human_score, NULL) human_score,
            COALESCE(md.occurred_at, NULL) occurred_at, COALESCE(md.extend_count, NULL) extend_count
            FROM smp
            LEFT JOIN match_data md ON md.time_id=smp.time_id
            ORDER BY started_at DESC, occurred_at DESC
            ",
            extract.server.server_id, extract.player.player_id, session_id
        ).fetch_all(&*app.pool).await {
            Ok(res) => res,
            Err(err) => {
                tracing::warn!("Failed to fetch session maps: {}", err);
                return response!(internal_server_error);
            }
        };
        let mut mapped = HashMap::new();
        for map_data in map_played.into_iter(){
            let map_time_id = map_data.time_id.clone();
            if !mapped.contains_key(&map_time_id){
                let mut played: PlayerSessionMapPlayed = map_data.clone().into();
                played.match_data_hidden = user_token.is_none();
                mapped.insert(map_time_id, played);
            }
            if user_token.is_none() || map_data.is_match_empty(){
                continue;
            }
            let match_data: MatchData = map_data.into();
            if let Some(data) = mapped.get_mut(&map_time_id){
                data.match_data.push(match_data);
            }
        }

        response!(ok mapped.into_values().collect())
    }
    /// Force a refresh of a player's infraction (ban/mute) records from their source system.
    ///
    /// Marks matching infractions as pending an update, then fetches each one's current state
    /// from its originating anti-cheat/ban-tracking service in parallel.
    #[oai(path = "/servers/:server_id/players/:player_id/infraction_update", method="get")]
    async fn get_force_player_infraction_update(
        &self, data: Data<&AppData>, extract: PlayerExtractor,
        OptionalAnonymousTokenBearer(_user_token): OptionalAnonymousTokenBearer,
    ) -> Response<PlayerInfractionUpdate>{
        let pool = &*data.pool.clone();
        let rows = if extract.server.server_id == NIDE_SERVER_ID{
            sqlx::query_as!(DbPlayerInfraction, "
                UPDATE public.server_infractions
                SET pending_update = TRUE
                WHERE payload->>'server_id' = $2
                    AND payload->>'steam64_id' = $1
                RETURNING
                    infraction_id,
                    \"source\",
                    payload->>'reason' AS reason,
                    payload->>'admin' AS by,
                    NULL AS admin_avatar,
                    (payload->>'flags')::bigint AS flags,
                    to_timestamp((payload->>'invoked_on')::double precision::bigint) AS infraction_time
            ", extract.player.player_id, extract.server.server_id).fetch_all(pool).await
        }else{
            sqlx::query_as!(DbPlayerInfraction, "
                UPDATE public.server_infractions
                SET pending_update = TRUE
                WHERE payload->'player' ? 'gs_id'
                    AND payload->>'server_id' = $2
                    AND payload->'player'->>'gs_id' = $1
                RETURNING
                    infraction_id,
                    \"source\",
                    payload->>'reason' AS reason,
                    payload->'admin'->>'admin_name' AS by,
                    payload->'admin'->>'avatar_id' AS admin_avatar,
                    (payload->>'flags')::bigint AS flags,
                    to_timestamp((payload->>'created')::double precision::bigint) AS infraction_time
            ", extract.player.associated_player_id.clone().unwrap_or(extract.player.player_id.clone()), extract.server.server_id).fetch_all(pool).await
        };
        let result = or_ise!(rows);

        let mut tasks = vec![];
        for infraction in result {
            let task = task::spawn(async move {
                let new_infraction = if !has_infraction_info_api(&infraction.source) {
                    None
                } else {
                    match fetch_infraction(&infraction.infraction_id, &infraction.source).await {
                        Ok(result) => Some(result),
                        Err(e) => {
                            tracing::warn!("Something went wrong fetching {} ({}): {e}", infraction.infraction_id, infraction.source);
                            None
                        }
                    }
                };
                InfractionCombined {
                    new_infraction,
                    old_infraction: infraction.into(),
                }
            });

            tasks.push(task);
        }

        let fake_update: Vec<InfractionCombined> = join_all(tasks)
            .await
            .into_iter()
            .filter_map(Result::ok)
            .collect();
        response!(ok PlayerInfractionUpdate {
            id: extract.player.player_id.clone(),
            infractions: fake_update.iter_into(),
        })
    }
    /// A player's infraction (ban/mute) history on a server, newest first.
    #[oai(path = "/servers/:server_id/players/:player_id/infractions", method = "get", operation_id = "get_player_infractions", tag = "ApiTags::Mcp")]
    async fn get_player_infractions(&self, Data(data): Data<&AppData>, extract: PlayerExtractor, OptionalAnonymousTokenBearer(_user_token): OptionalAnonymousTokenBearer) -> Response<Vec<PlayerInfraction>> {
        let pool = &*data.pool.clone();
        let sql = if extract.server.server_id == NIDE_SERVER_ID{
            sqlx::query_as!(DbPlayerInfraction, "
                SELECT
                    infraction_id,
                    source,
                    payload->>'reason' reason,
                    payload->>'admin' as by,
                    NULL as admin_avatar,
                    (payload->>'flags')::bigint flags,
                    to_timestamp((payload->>'invoked_on')::double precision::bigint) infraction_time
                FROM public.server_infractions
                WHERE payload->>'server_id' = $2
                    AND payload->>'steam64_id' = $1
                ORDER BY infraction_time DESC
            ", extract.player.player_id, extract.server.server_id).fetch_all(pool).await
        }else{
            sqlx::query_as!(DbPlayerInfraction, "
                SELECT
                    infraction_id,
                    source,
                    payload->>'reason' reason,
                    payload->'admin'->>'admin_name' as by,
                    payload->'admin'->>'avatar_id' as admin_avatar,
                    (payload->>'flags')::bigint flags,
                    to_timestamp((payload->>'created')::double precision::bigint) infraction_time
                FROM public.server_infractions
                WHERE payload->'player' ? 'gs_id'
                    AND payload->>'server_id' = $2
                    AND payload->'player'->>'gs_id' = $1
                ORDER BY infraction_time DESC
            ", extract.player.associated_player_id.clone().unwrap_or(extract.player.player_id.clone()), extract.server.server_id).fetch_all(pool).await
        };
        let result = or_ise!(sql);
        response!(ok result.iter_into())
    }
    /// Full profile for a player on a server: playtime, rank and related stats in one call.
    ///
    /// Backed by `PlayerWorker`'s cache. When nothing current is cached this falls back to db.
    ///
    /// With a `period` (`YYYY`, `YYYY-MM` or an inclusive `YYYY-MM-DD..YYYY-MM-DD` range, UTC) the
    /// playtime and category cover only that year, month or range and `ranks` is null, since ranks
    /// are all-time. A period is calculated on request and only cached, with no stored fallback, so
    /// its first request reports still calculating.
    #[oai(path = "/servers/:server_id/players/:player_id/detail", method = "get", operation_id = "get_player_detail", tag = "ApiTags::Mcp")]
    async fn get_player_detail(
        &self, Data(app): Data<&AppData>, Query(period): Query<Option<PeriodParam>>,
        extract: PlayerExtractor,
        OptionalAnonymousTokenBearer(user_token): OptionalAnonymousTokenBearer,
    ) -> Response<DetailedPlayer>{
        let player_id = extract.player.player_id.clone();
        let ctx = PlayerContext::from(extract);
        let mut result = app.player_worker.get_detail(&ctx, flatten_period(period)).await;
        if let Ok(detail) = result.as_mut() {
            detail.country_code = visible_country(app, &player_id, user_token.as_ref().map(|t| t.user_id())).await;
        }
        handle_worker_player_result(result)
    }
    /// The UTC years and months in which a player has completed sessions on a server, newest year
    /// first, for choosing a `period` on the other player routes.
    #[oai(path = "/servers/:server_id/players/:player_id/periods", method = "get", operation_id = "get_player_periods", tag = "ApiTags::Mcp")]
    async fn get_player_periods(
        &self, Data(app): Data<&AppData>, extract: PlayerExtractor,
        OptionalAnonymousTokenBearer(_user_token): OptionalAnonymousTokenBearer,
    ) -> Response<Vec<PeriodYear>>{
        let server_id = &extract.server.server_id;
        let player_id = &extract.player.player_id;
        let pool = &*app.pool;
        let func = || sqlx::query_as!(DbPeriodMonth, "
            SELECT DISTINCT
                EXTRACT(YEAR FROM m)::int AS \"year!\",
                EXTRACT(MONTH FROM m)::int AS \"month!\"
            FROM player_server_session pss
            CROSS JOIN LATERAL generate_series(
                date_trunc('month', pss.started_at AT TIME ZONE 'UTC'),
                date_trunc('month', pss.ended_at AT TIME ZONE 'UTC'),
                INTERVAL '1 month'
            ) AS m
            WHERE pss.server_id = $1 AND pss.player_id = $2 AND pss.ended_at IS NOT NULL
            ORDER BY 1 DESC, 2
        ", server_id, player_id).fetch_all(pool);

        let key = format!("player-periods:{server_id}:{player_id}:{}", extract.key.current);
        let result = or_ise!(cached_response(&key, &app.cache, DAY, func).await);
        response!(ok group_periods(result.result))
    }
    /// A player's Steam profile picture, in full and medium sizes.
    ///
    /// Not server-scoped. Requires a Steam profile-picture provider to be configured; 501s
    /// otherwise. Resolves non-Steam-ID player identifiers through their associated Steam ID.
    #[oai(path = "/players/:player_id/pfp", method = "get")]
    async fn get_player_pfp(
        &self, Data(app): Data<&AppData>, Path(player_id): Path<String>,
        OptionalTokenBearer(user_token): OptionalTokenBearer,
    ) -> Response<PlayerProfilePicture>{
        if !hidden_pfp_ids(app, user_token.as_ref().map(|t| t.id), std::slice::from_ref(&player_id)).await.is_empty() {
            return response!(err "No profile picture!!", ErrorCode::NotFound);
        }
        let original_player_id = player_id;
        let Some(provider) = &app.steam_provider else {
            return response!(err "This feature is disabled.", ErrorCode::NotImplemented)
        };
        let player_id = match original_player_id.clone().parse::<i64>() {
            Ok(p) => p,
            Err(_) => {
                let Ok(player) = sqlx::query_as!(DbPlayer,
                    "SELECT player_id, player_name, created_at, associated_player_id FROM player WHERE player_id=$1",
                    original_player_id).fetch_one(&*app.pool).await else {
                    return response!(err "No profile picture!!", ErrorCode::NotFound);
                };
                if let Some(p_id) = player.associated_player_id{
                    let Ok(converted) = p_id.parse::<i64>() else {
                        tracing::warn!("Found invalid player_id from associated_player_id.");
                        return response!(internal_server_error);
                    };
                    converted
                }else{
                    return response!(err "No profile picture!!", ErrorCode::NotFound);
                }
            }
        };

        let Ok(profile) = get_profile(&app.cache, provider, &player_id).await else {
            tracing::warn!("Provider is broken");
            return response!(err "Broken", ErrorCode::InternalServerError)
        };

        response!(ok PlayerProfilePicture::from_full_url(original_player_id, profile.url))
    }
    /// Steam profile pictures for up to 100 comma-separated player IDs, keyed by the requested ID.
    ///
    /// Not server-scoped. IDs without a picture are left out, as are IDs whose picture is not cached
    /// and that the provider has not answered for within half a second; their lookup keeps running,
    /// so `/players/{player_id}/pfp` or a later bulk request picks it up.
    #[oai(path = "/players/pfps", method = "get")]
    async fn get_player_pfps(
        &self, Data(app): Data<&AppData>, Query(ids): Query<KeyList>,
        OptionalTokenBearer(user_token): OptionalTokenBearer,
    ) -> Response<HashMap<String, PlayerProfilePicture>>{
        let Some(provider) = &app.steam_provider else {
            return response!(err "This feature is disabled.", ErrorCode::NotImplemented)
        };
        let hidden = hidden_pfp_ids(app, user_token.as_ref().map(|t| t.id), &ids.0).await;
        let mut steam_ids: Vec<(String, i64)> = vec![];
        let mut unresolved: Vec<String> = vec![];
        for id in ids.0.into_iter().filter(|id| !hidden.contains(id)) {
            match id.parse::<i64>() {
                Ok(steam_id) => steam_ids.push((id, steam_id)),
                Err(_) => unresolved.push(id),
            }
        }
        if !unresolved.is_empty() {
            let rows = or_ise!(sqlx::query!(
                "SELECT player_id, associated_player_id FROM player WHERE player_id = ANY($1)",
                &unresolved[..]
            ).fetch_all(&*app.pool).await);
            for row in rows {
                if let Some(steam_id) = row.associated_player_id.and_then(|p| p.parse::<i64>().ok()) {
                    steam_ids.push((row.player_id, steam_id));
                }
            }
        }

        let deadline = tokio::time::Instant::now() + PFP_BULK_TIMEOUT;
        let lookups = steam_ids.into_iter().map(|(id, steam_id)| {
            let cache = app.cache.clone();
            let provider = provider.clone();
            let handle = task::spawn(async move { get_profile(&cache, &provider, &steam_id).await });
            async move {
                match tokio::time::timeout_at(deadline, handle).await {
                    Ok(Ok(Ok(profile))) => Some((id.clone(), PlayerProfilePicture::from_full_url(id, profile.url))),
                    _ => None,
                }
            }
        });
        let pictures = join_all(lookups).await.into_iter().flatten().collect();
        response!(ok pictures)
    }
    /// Players who were likely playing alongside this player during a given session.
    ///
    /// A heuristic ("might" — not a confirmed friends list) based on overlapping session time.
    /// Backed by `PlayerWorker`'s cache. Requires login.
    #[oai(path="/servers/:server_id/players/:player_id/sessions/:session_id/might_friends", method="get")]
    async fn get_player_approximate_friend(
        &self, Data(app): Data<&AppData>,
        RequiredAnonymousTokenBearer(user_token): RequiredAnonymousTokenBearer,
        extract: PlayerExtractor, Path(session_id): Path<String>,
    ) -> Response<Vec<PlayerSeen>>{
        let server_id = extract.server.server_id.clone();
        let ctx = PlayerContext::from(extract);
        let mut rows = match app.player_worker.get_player_approximate_friend(&ctx, &session_id).await {
            Ok(rows) => rows,
            Err(e) => return handle_worker_player_result(Err(e)),
        };
        let anonymizer = BriefAnonymizer::new(app, &server_id, Some(user_token.user_id())).await;
        or_ise!(anonymizer.apply(app, &mut rows).await);
        response!(ok rows)
    }
    /// Who a player has played with on a server: the players who spent the most time on the
    /// server alongside them, all-time.
    ///
    /// Reads the stored list only and never runs the full calculation; the list is (re)built on
    /// request by `POST .../might_friends/calculate`. Each calculation saves that moment's top 100,
    /// and players who later fall out of the top 100 keep their old, stale entry, so the list can
    /// hold more than 100. `calculated_at` says how current it is, `is_stale` whether newer
    /// sessions exist, and `is_calculating` whether a recalculation is under way. Sorted by time
    /// together, 20 per page (`page` starts at 0).
    ///
    /// Time together is symmetric, so every calculation also saves each pair for the other player.
    /// A player who was never calculated can therefore already list the players whose own
    /// calculation included them; `calculated_at` stays null until their own calculation runs.
    ///
    /// `q` filters by player name. If no stored player matches a `q` of 3 or more characters, the
    /// time together with every matching player on the server (up to the 100 closest names) is
    /// calculated on the spot instead, keeping only those who ever played together, and
    /// `live_search` is set. Anonymized players show as "Anonymous" and never match `q`. Bots are
    /// left out.
    ///
    /// With a `period` (`YYYY`, `YYYY-MM` or an inclusive `YYYY-MM-DD..YYYY-MM-DD` range, UTC) the
    /// list is instead the top 100 for that year, month or range, calculated on request and only
    /// cached; `is_calculating` is set while it runs. In a period, `q` only filters whatever is
    /// already cached: it never starts the calculation and never falls back to the live search.
    ///
    /// Requires login.
    #[oai(path="/servers/:server_id/players/:player_id/might_friends", method="get")]
    async fn get_player_might_friends(
        &self, Data(app): Data<&AppData>,
        RequiredAnonymousTokenBearer(user_token): RequiredAnonymousTokenBearer,
        Query(period): Query<Option<PeriodParam>>,
        extract: PlayerExtractor,
        Query(q): Query<Option<String>>, Query(page): Query<Option<i64>>,
    ) -> Response<PlayerMightFriendsPage>{
        let server_id = extract.server.server_id.clone();
        let ctx = PlayerContext::from(extract);
        let mut result = match app.player_worker.get_might_friends(&ctx, q.as_deref(), page.unwrap_or(0), flatten_period(period)).await {
            Ok(result) => result,
            Err(e) => return handle_worker_player_result(Err(e)),
        };
        let anonymizer = BriefAnonymizer::new(app, &server_id, Some(user_token.user_id())).await;
        if q.as_deref().is_some_and(|q| !q.trim().is_empty()) {
            or_ise!(anonymizer.retain_visible(app, &mut result.rows).await);
        } else {
            or_ise!(anonymizer.apply(app, &mut result.rows).await);
        }
        response!(ok result)
    }
    /// Asks for this player's "played with" list to be recalculated in the background.
    ///
    /// Only queues work when the player has a completed session newer than the stored list
    /// (`queued`); otherwise reports `up_to_date`, `calculating` or `no_sessions`. Poll
    /// `GET .../might_friends` until `calculated_at` changes. Requires login.
    #[oai(path="/servers/:server_id/players/:player_id/might_friends/calculate", method="post")]
    async fn calculate_player_might_friends(
        &self, Data(app): Data<&AppData>, _auth: RequiredAnonymousTokenBearer, extract: PlayerExtractor,
    ) -> Response<MightFriendsCalculation>{
        let ctx = PlayerContext::from(extract);
        handle_worker_player_result(
            app.player_worker.calculate_might_friends(&ctx).await
                .map(|status| MightFriendsCalculation { status })
        )
    }
    /// A player's most-played maps on a server. Backed by `PlayerWorker`'s cache.
    ///
    /// With a `period` (`YYYY`, `YYYY-MM` or an inclusive `YYYY-MM-DD..YYYY-MM-DD` range, UTC) the
    /// time covers only that year, month or range and every `rank` is 0, since map ranks are
    /// all-time. Periods are calculated on request and only cached.
    #[oai(path = "/servers/:server_id/players/:player_id/most_played_maps", method = "get", operation_id = "get_player_most_played_maps", tag = "ApiTags::Mcp")]
    async fn get_player_most_played(
        &self, Data(app): Data<&AppData>, Query(period): Query<Option<PeriodParam>>,
        extract: PlayerExtractor,
        OptionalAnonymousTokenBearer(_user_token): OptionalAnonymousTokenBearer,
    ) -> Response<Vec<PlayerMostPlayedMap>>{
        let ctx = PlayerContext::from(extract);
        handle_worker_player_result(app.player_worker.get_most_played_maps(&ctx, flatten_period(period)).await)
    }
    /// A player's playtime broken down by geographic region. Backed by `PlayerWorker`'s cache.
    ///
    /// `period` narrows the figures to one UTC calendar year (`YYYY`), month (`YYYY-MM`) or
    /// inclusive range of days (`YYYY-MM-DD..YYYY-MM-DD`); `all` or no value is all-time. A period
    /// is calculated on request and only cached, so its first request may report that it is still
    /// calculating.
    #[oai(path = "/servers/:server_id/players/:player_id/regions", method = "get", operation_id = "get_player_regions", tag = "ApiTags::Mcp")]
    async fn get_player_region(
        &self, Data(app): Data<&AppData>, Query(period): Query<Option<PeriodParam>>,
        extract: PlayerExtractor,
        OptionalAnonymousTokenBearer(_user_token): OptionalAnonymousTokenBearer,
    ) -> Response<Vec<PlayerRegionTime>>{
        let ctx = PlayerContext::from(extract);
        handle_worker_player_result(app.player_worker.get_regions(&ctx, flatten_period(period)).await)
    }
}
const PFP_BULK_TIMEOUT: Duration = Duration::from_millis(500);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scraped_sources_skip_the_info_api() {
        for source in [
            "https://bans.cola-team.es/index.php?p=banlist",
            "https://www.skial.com/panel/bans",
            "https://bans.otaku.tf/comms",
            "https://rsscs2.kr/bans/index.php?p=commslist",
        ] {
            assert!(!has_infraction_info_api(source), "{source}");
        }
        assert!(has_infraction_info_api("https://bans.gflclan.com"));
    }
}
