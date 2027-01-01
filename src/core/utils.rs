use std::collections::{HashMap, HashSet};
use std::env;
use std::fmt::Display;
use std::future::Future;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use chrono::{DateTime, Utc};
use deadpool_redis::Pool;
use moka::future::Cache as MokaCache;
use jsonwebtoken::{decode, Algorithm, DecodingKey, Validation};
use poem::{FromRequest, Request};
use poem::http::StatusCode;
use poem_openapi::{Enum, Object};
use poem_openapi::auth::{Bearer, BearerAuthorization};
use poem_openapi::types::{ParseFromJSON, ToJSON};
use rand::distr::Alphanumeric;
use rand::RngExt;
use redis::{RedisResult, ValueComparison};
use redis::AsyncCommands;
use rust_fuzzy_search::fuzzy_search_threshold;
use serde::{Deserialize, Serialize};
use serde::de::DeserializeOwned;
use sqlx::{postgres::types::PgInterval, types::time::{Date, OffsetDateTime, Time, UtcOffset}, Postgres};
use sqlx::postgres::types::PgTimeTz;
use uuid::Uuid;
use crate::{response, FastCache, AppData};
use crate::api_models::common::*;
use crate::api_models::misc::ProviderResponse;
use crate::api_models::players::{PlayerBrief, PlayerDetailSession, PlayerTableRank, PlayerSeen, SteamProfileBackground, SteamProfileItems};
use crate::api_models::radars::CountryPlayer;
use crate::api_models::recaps::{RecapChampion, RecapNewcomer, RecapPlayer};
use crate::models::players::DbPlayerBrief;
use crate::models::servers::DbServer;
use crate::workers::*;

pub const ANNOUNCEMENTS_CACHE_KEY: &str = "announced";
pub const HOUR: u64 = 60 * 60;
pub const DAY: u64 = 24 * 60 * 60;
pub fn get_env(name: &str) -> String{
    env::var(name).expect(&format!("Couldn't load environment '{name}'"))
}
pub const ISSUER: &str = "ze-graph";

pub struct UserToken{
    pub id: i64,
    pub global_name: String,
}

fn parse_user_from_token(token: &str) -> Option<UserToken> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.set_issuer(&[ISSUER]);

    if let Some(token_data) = decode::<Claims>(
        token,
        &DecodingKey::from_secret(get_env("NEXTAUTH_SECRET").as_ref()),
        &validation
    ).ok() {
        let Ok(id) = token_data.claims.sub.parse::<i64>() else {
            return None
        };
        let token = UserToken { id, global_name: token_data.claims.name };
        return Some(token)
    }
    None
}

pub struct TokenBearer(pub UserToken);
impl<'a> FromRequest<'a> for TokenBearer {
    async fn from_request(req: &'a Request, _body: &mut poem::RequestBody) -> poem::Result<Self> {
        <Self as BearerAuthorization>::from_request(req)
    }
}

impl BearerAuthorization for TokenBearer {
    fn from_request(req: &Request) -> poem::Result<Self> {
        let bearer = Bearer::from_request(req)?;
        let user_token = parse_user_from_token(&bearer.token)
            .ok_or_else(|| poem::Error::from_string("Invalid token", StatusCode::FORBIDDEN))?;
        Ok(Self(user_token))
    }
}

pub struct OptionalTokenBearer(pub Option<UserToken>);

impl<'a> FromRequest<'a> for OptionalTokenBearer {
    async fn from_request(req: &'a Request, _body: &mut poem::RequestBody) -> poem::Result<Self> {
        <Self as BearerAuthorization>::from_request(req)
    }
}

impl BearerAuthorization for OptionalTokenBearer {
    fn from_request(req: &Request) -> poem::Result<Self> {
        let auth = Bearer::from_request(req).ok();
        if let Some(bearer) = &auth{
            let Some(user) = parse_user_from_token(&bearer.token) else {
                return Ok(Self(None));
            };
            return Ok(Self(Some(user)))
        }
        Ok(Self(None))
    }
}

async fn check_player_anonymization_internal(
    data: &AppData,
    player_id: &str,
    server_id: &str,
    user_token: &UserToken,
) -> Result<bool, StatusCode> {
    let community_id = server_community_id(data, server_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let Some(community_id) = community_id else {
        return Ok(true);
    };

    if can_view_player_in_community(data, player_id, community_id, Some(user_token.id))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    {
        Ok(true)
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

async fn server_community_id(app: &AppData, server_id: &str) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<Uuid>>(
        "SELECT community_id FROM server WHERE server_id = $1",
    )
    .bind(server_id)
    .fetch_optional(&*app.pool)
    .await
    .map(Option::flatten)
}

/// Whether anyone may see `player_id` on `server_id`'s community: false once they anonymized.
pub async fn player_public_on_server(app: &AppData, player_id: &str, server_id: &str) -> Result<bool, sqlx::Error> {
    match server_community_id(app, server_id).await? {
        Some(community_id) => can_view_player_in_community(app, player_id, community_id, None).await,
        None => Ok(true),
    }
}

pub async fn can_view_player_in_community(
    app: &AppData,
    player_id: &str,
    community_id: Uuid,
    viewer_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    struct PlayerVisibilityCheck {
        owner_id: String,
        anonymized: bool,
        is_superuser: bool,
        is_community_admin: bool,
    }

    let check = sqlx::query_as!(
        PlayerVisibilityCheck,
        r#"SELECT
            COALESCE(p.associated_player_id, p.player_id) AS "owner_id!",
            COALESCE(ua.anonymized, FALSE) AS "anonymized!",
            COALESCE(website.is_superuser($3::BIGINT), FALSE) AS "is_superuser!",
            COALESCE(website.is_community_admin($3::BIGINT, $2), FALSE) AS "is_community_admin!"
         FROM player p
         LEFT JOIN website.effective_user_anonymization ua
           ON ua.user_id::TEXT = COALESCE(p.associated_player_id, p.player_id)
          AND ua.community_id = $2
         WHERE p.player_id = $1"#,
        player_id,
        community_id,
        viewer_id,
    )
    .fetch_optional(&*app.pool)
    .await?;

    let Some(check) = check else {
        return Ok(true);
    };

    Ok(visibility_allows(
        check.anonymized,
        &check.owner_id,
        viewer_id,
        check.is_superuser,
        check.is_community_admin,
    ))
}

fn visibility_allows(
    anonymized: bool,
    owner_id: &str,
    viewer_id: Option<i64>,
    is_superuser: bool,
    is_community_admin: bool,
) -> bool {
    !anonymized
        || viewer_id.is_some_and(|id| owner_id == id.to_string())
        || is_superuser
        || is_community_admin
}

pub async fn check_superuser(app: &AppData, user_id: i64) -> bool{
    let Ok(is_superuser) = sqlx::query_scalar!(
        "SELECT website.is_superuser($1)",
        user_id
    )
        .fetch_optional(&*app.pool)
        .await else {
        return false
    };

    is_superuser == Some(Some(true))
}

pub async fn check_map_manager(app: &AppData, user_id: i64) -> bool{
    let Ok(is_map_manager) = sqlx::query_scalar!(
        "SELECT website.is_map_manager($1)",
        user_id
    )
        .fetch_optional(&*app.pool)
        .await else {
        return false
    };

    is_map_manager == Some(Some(true))
}

pub async fn check_superuser_or_map_manager(app: &AppData, user_id: i64) -> bool {
    check_superuser(app, user_id).await || check_map_manager(app, user_id).await
}

/// Fails closed: an unreadable answer counts as anonymized. Use [`player_activity_anonymized`]
/// where the caller can answer with an error instead.
pub async fn is_player_activity_anonymized(app: &AppData, server_id: &str, player_id: &str) -> bool {
    player_activity_anonymized(app, server_id, player_id).await.unwrap_or(true)
}

pub async fn player_activity_anonymized(app: &AppData, server_id: &str, player_id: &str) -> Result<bool, sqlx::Error> {
    let Some(community_id) = server_community_id(app, server_id).await? else {
        return Ok(false);
    };

    let func = || async {
        can_view_player_in_community(app, player_id, community_id, None)
            .await
            .map(|visible| !visible)
    };
    let key = format!("anon-check-v3:{server_id}:{player_id}");
    cached_response(&key, &app.cache, 15, func)
        .await
        .map(|result| result.result)
}

/// Which players among `player_ids` are anonymized, read live (never from a cache or the
/// `server_player_names` view). `server_id: None` means anonymized in any community.
///
/// Callers must not answer with unmasked rows on an error. Returning the error (a 500) is better
/// than masking everyone: a masked 200 looks normal, so nginx and Next cache it for everybody.
pub async fn anonymized_player_ids(
    app: &AppData,
    server_id: Option<&str>,
    player_ids: &[String],
) -> Result<HashSet<String>, sqlx::Error> {
    if player_ids.is_empty() {
        return Ok(HashSet::new());
    }
    sqlx::query_scalar!(
        r#"SELECT t.player_id AS "player_id!"
           FROM unnest($1::TEXT[]) AS t(player_id)
           WHERE CASE WHEN $2::TEXT IS NULL
                      THEN website.is_player_anonymized_anywhere(t.player_id)
                      ELSE COALESCE(website.is_player_anonymized_on_server(t.player_id, $2), FALSE)
                 END"#,
        player_ids,
        server_id,
    )
    .fetch_all(&*app.pool)
    .await
    .map(|rows| rows.into_iter().collect())
    .inspect_err(|e| tracing::error!("Anonymization lookup failed: {e}"))
}

pub struct BriefAnonymizer {
    reveal_all: bool,
    viewer_player_ids: HashSet<String>,
    server_id: Option<String>,
}

impl BriefAnonymizer {
    /// Rows from `server_id`: superusers and that community's admins see everyone.
    pub async fn new(app: &AppData, server_id: &str, viewer_id: Option<i64>) -> Self {
        let server_id = Some(server_id.to_string());
        let Some(viewer_id) = viewer_id else {
            return Self { reveal_all: false, viewer_player_ids: HashSet::new(), server_id };
        };
        let reveal_all = check_superuser(app, viewer_id).await
            || is_community_admin_of_server(app, viewer_id, server_id.as_deref().unwrap_or_default()).await;
        Self { reveal_all, viewer_player_ids: viewer_player_ids(app, viewer_id).await, server_id }
    }

    /// Rows spanning communities: a player anonymized anywhere is hidden; only superusers see them.
    pub async fn global(app: &AppData, viewer_id: Option<i64>) -> Self {
        let Some(viewer_id) = viewer_id else {
            return Self { reveal_all: false, viewer_player_ids: HashSet::new(), server_id: None };
        };
        let reveal_all = check_superuser(app, viewer_id).await;
        Self { reveal_all, viewer_player_ids: viewer_player_ids(app, viewer_id).await, server_id: None }
    }

    pub fn reveals_all(&self) -> bool {
        self.reveal_all
    }

    pub fn viewer_player_ids(&self) -> Vec<String> {
        self.viewer_player_ids.iter().cloned().collect()
    }

    /// Fails closed: false when anonymization cannot be read.
    pub async fn can_see(&self, app: &AppData, player_id: &str) -> bool {
        self.reveal(player_id)
            || anonymized_player_ids(app, self.server_id.as_deref(), &[player_id.to_string()]).await
                .is_ok_and(|hidden| hidden.is_empty())
    }

    fn reveal(&self, player_id: &str) -> bool {
        self.reveal_all || self.viewer_player_ids.contains(player_id)
    }

    /// Re-reads every row's anonymization live, so a stale flag from a cache or materialized view
    /// can never unmask anyone, then masks what this viewer may not see.
    pub async fn apply<T: AnonRow>(&self, app: &AppData, rows: &mut [T]) -> Result<(), sqlx::Error> {
        self.refresh(app, rows).await?;
        self.apply_flags(rows);
        Ok(())
    }

    /// Like [`Self::apply`], but drops hidden rows instead of masking them. Use it wherever the
    /// rows were picked by a name or id search, since a masked hit still confirms a match.
    pub async fn retain_visible<T: AnonRow>(&self, app: &AppData, rows: &mut Vec<T>) -> Result<(), sqlx::Error> {
        self.refresh(app, rows).await?;
        self.retain_flags(rows);
        Ok(())
    }

    async fn refresh<T: AnonRow>(&self, app: &AppData, rows: &mut [T]) -> Result<(), sqlx::Error> {
        let ids: Vec<String> = rows.iter().map(|row| row.row_id().to_string()).collect();
        let anonymized = anonymized_player_ids(app, self.server_id.as_deref(), &ids).await?;
        for row in rows.iter_mut() {
            let hidden = anonymized.contains(row.row_id());
            row.set_anonymous(hidden);
        }
        Ok(())
    }

    fn apply_flags<T: AnonRow>(&self, rows: &mut [T]) {
        for row in rows.iter_mut() {
            let hidden = row.is_anonymous();
            if hidden && !self.reveal(row.row_id()) {
                row.mask();
            } else {
                row.set_anonymous(false);
            }
            row.set_hidden_from_others(hidden);
        }
    }

    fn retain_flags<T: AnonRow>(&self, rows: &mut Vec<T>) {
        rows.retain(|row| !(row.is_anonymous() && !self.reveal(row.row_id())));
        self.apply_flags(rows);
    }
}

async fn viewer_player_ids(app: &AppData, viewer_id: i64) -> HashSet<String> {
    let viewer_id = viewer_id.to_string();
    sqlx::query_scalar::<_, String>(
        "SELECT player_id FROM player WHERE player_id = $1 OR associated_player_id = $1",
    )
    .bind(&viewer_id)
    .fetch_all(&*app.pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .chain(std::iter::once(viewer_id))
    .collect()
}

async fn is_community_admin_of_server(app: &AppData, user_id: i64, server_id: &str) -> bool {
    sqlx::query_scalar!(
        "SELECT COALESCE(website.is_community_admin($1, s.community_id), FALSE)
         FROM server s WHERE s.server_id = $2",
        user_id, server_id
    )
    .fetch_optional(&*app.pool)
    .await
    .ok()
    .flatten()
    .flatten()
    .unwrap_or(false)
}

pub trait AnonRow {
    fn row_id(&self) -> &str;
    fn is_anonymous(&self) -> bool;
    fn set_anonymous(&mut self, value: bool);
    fn set_hidden_from_others(&mut self, value: bool);
    fn mask(&mut self);
}

macro_rules! anon_row {
    (@mask $s:ident, rotate_id) => { $s.id = Uuid::new_v4().to_string(); };
    (@mask $s:ident, rotate_session) => {
        $s.id = Uuid::new_v4().to_string();
        $s.session_id = Uuid::new_v4().to_string();
    };
    ($($t:ty => $new_id:tt),* $(,)?) => {$(
        impl AnonRow for $t {
            fn row_id(&self) -> &str { &self.id }
            fn is_anonymous(&self) -> bool { self.is_anonymous }
            fn set_anonymous(&mut self, value: bool) { self.is_anonymous = value; }
            fn set_hidden_from_others(&mut self, value: bool) { self.hidden_from_others = value; }
            fn mask(&mut self) {
                self.name = "Anonymous".to_string();
                anon_row!(@mask self, $new_id);
                self.is_anonymous = true;
                self.hidden_from_others = true;
            }
        }
    )*};
}

anon_row!(PlayerTableRank => rotate_id, PlayerBrief => rotate_id, PlayerSeen => rotate_id, CountryPlayer => rotate_id, PlayerDetailSession => rotate_session,
    RecapPlayer => rotate_id, RecapNewcomer => rotate_id, RecapChampion => rotate_id);

impl AnonRow for &mut (dyn AnonRow + Send) {
    fn row_id(&self) -> &str { (**self).row_id() }
    fn is_anonymous(&self) -> bool { (**self).is_anonymous() }
    fn set_anonymous(&mut self, value: bool) { (**self).set_anonymous(value) }
    fn set_hidden_from_others(&mut self, value: bool) { (**self).set_hidden_from_others(value) }
    fn mask(&mut self) { (**self).mask() }
}

#[allow(dead_code)]
pub struct UserTokenAuthorized{
    user_token: UserToken,
    authorized: bool,
}
impl UserTokenAuthorized {
    pub fn user_id(&self) -> i64 { self.user_token.id }
}
pub struct OptionalAnonymousTokenBearer(pub Option<UserTokenAuthorized>);

impl<'a> FromRequest<'a> for OptionalAnonymousTokenBearer {
    async fn from_request(req: &'a Request, _body: &mut poem::RequestBody) -> poem::Result<Self> {
        let auth = Bearer::from_request(req).ok();

        let player_id = req.raw_path_param("player_id")
            .ok_or_else(|| poem::Error::from_string("Missing player_id", StatusCode::BAD_REQUEST))?;

        let server_id = req.raw_path_param("server_id")
            .ok_or_else(|| poem::Error::from_string("Missing server_id", StatusCode::BAD_REQUEST))?;

        let data: &AppData = req.data()
            .ok_or_else(|| poem::Error::from_string("Missing AppData", StatusCode::INTERNAL_SERVER_ERROR))?;

        let Some(user_token) = auth.and_then(|bearer| parse_user_from_token(&bearer.token)) else {
            let anonymized = player_activity_anonymized(data, server_id, player_id).await.map_err(|e| {
                tracing::error!("Anonymization check failed for {player_id} on {server_id}: {e}");
                poem::Error::from_string("Something went wrong", StatusCode::INTERNAL_SERVER_ERROR)
            })?;
            if anonymized {
                return Err(poem::Error::from_string("Access forbidden", StatusCode::FORBIDDEN));
            }
            return Ok(Self(None));
        };

        let authorized = check_player_anonymization_internal(data, player_id, server_id, &user_token)
            .await
            .map_err(|status| poem::Error::from_string("Access forbidden", status))?;


        Ok(Self(Some(UserTokenAuthorized { user_token, authorized })))
    }
}

/// How many of a player's sessions (newest first) a logged-out visitor can page through; anything
/// past it needs a login. Deters scraping full session histories.
pub const ANONYMOUS_SESSION_ROWS: i64 = 90;
/// How many of a map's top players a logged-out visitor can see; later pages and name searches need
/// a login. Deters scraping full rankings.
pub const ANONYMOUS_TOP_PLAYERS: i64 = 10;

/// [`OptionalAnonymousTokenBearer`] for login-only player routes. A missing header is 401 and a
/// token that does not parse is 403, both decided before any database lookup; only then does the
/// usual anonymization rule (owner or admin) apply.
pub struct RequiredAnonymousTokenBearer(#[allow(dead_code)] pub UserTokenAuthorized);

impl<'a> FromRequest<'a> for RequiredAnonymousTokenBearer {
    async fn from_request(req: &'a Request, _body: &mut poem::RequestBody) -> poem::Result<Self> {
        let bearer = Bearer::from_request(req)?;
        let user_token = parse_user_from_token(&bearer.token)
            .ok_or_else(|| poem::Error::from_string("Invalid token", StatusCode::FORBIDDEN))?;

        let player_id = req.raw_path_param("player_id")
            .ok_or_else(|| poem::Error::from_string("Missing player_id", StatusCode::BAD_REQUEST))?;
        let server_id = req.raw_path_param("server_id")
            .ok_or_else(|| poem::Error::from_string("Missing server_id", StatusCode::BAD_REQUEST))?;
        let data: &AppData = req.data()
            .ok_or_else(|| poem::Error::from_string("Missing AppData", StatusCode::INTERNAL_SERVER_ERROR))?;

        let authorized = check_player_anonymization_internal(data, player_id, server_id, &user_token)
            .await
            .map_err(|status| poem::Error::from_string("Access forbidden", status))?;

        Ok(Self(UserTokenAuthorized { user_token, authorized }))
    }
}
pub fn get_env_default(name: &str) -> Option<String>{
    env::var(name).ok()
}
pub fn get_env_bool(name: &str, default: bool) -> bool{
    get_env_bool_ok(name).unwrap_or(default)
}
pub fn get_env_bool_ok(name: &str) -> Option<bool>{
    env::var(name)
        .ok()
        .and_then(|s| s.trim().to_ascii_lowercase().parse::<bool>().ok())
}

pub trait ChronoToTime {
    fn to_db_time(&self) -> OffsetDateTime;
}
impl ChronoToTime for DateTime<Utc> {
    fn to_db_time(&self) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(self.timestamp()).unwrap_or(OffsetDateTime::new_in_offset(Date::MIN, Time::MIDNIGHT, UtcOffset::UTC))
    }
}
pub trait TimeToChrono{
    fn to_utc_time(&self) -> DateTime<Utc>;
    fn to_utc_optional(&self) -> Option<DateTime<Utc>>;
}
impl TimeToChrono for OffsetDateTime {
    fn to_utc_time(&self) -> DateTime<Utc>{
        db_to_utc(*self)
    }
    fn to_utc_optional(&self) -> Option<DateTime<Utc>>{
        Some(db_to_utc(*self))
    }
}
impl TimeToChrono for Option<OffsetDateTime> {
    fn to_utc_time(&self) -> DateTime<Utc>{
        db_to_utc(self.unwrap_or(smallest_date()))
    }
    fn to_utc_optional(&self) -> Option<DateTime<Utc>>{
        self.map(db_to_utc)
    }
}
pub fn format_pg_time_tz(pg_time: &PgTimeTz) -> DateTime<Utc> {
    db_to_utc(OffsetDateTime::new_in_offset(Date::MIN, pg_time.time.clone(), pg_time.offset))
}
pub fn smallest_date() -> OffsetDateTime{
    OffsetDateTime::new_in_offset(Date::MIN, Time::MIDNIGHT, UtcOffset::UTC)
}

pub fn db_to_utc(date: OffsetDateTime) -> DateTime<Utc>{
    DateTime::<Utc>::from_timestamp(date.unix_timestamp(), 0).unwrap_or_default()
}
pub fn retain_peaks<T: PartialEq + Clone>(points: Vec<T>, max_points: usize,
    comp_max: impl Fn(&T, &T) -> bool,
    comp_min: impl Fn(&T, &T) -> bool,
) -> Vec<T> {
    let total_points = points.len();
    if total_points <= max_points {
        return points;
    }

    let interval_size = (total_points as f64 / max_points as f64).ceil() as usize;
    let mut result: Vec<T> = Vec::with_capacity(max_points);

    for chunk in points.chunks(interval_size) {
        if chunk.is_empty() {
            continue;
        }

        let mut max_point = &chunk[0];
        let mut min_point = &chunk[0];

        for point in chunk.iter() {
            if comp_max(point, max_point) {
                max_point = point;
            }
            if comp_min(point, max_point) {
                min_point = point;
            }
        }

        result.push(chunk[0].clone());
        if min_point != &chunk[0] && min_point != &chunk[chunk.len() - 1] {
            result.push(min_point.clone());
        }
        if max_point != &chunk[0] && max_point != &chunk[chunk.len() - 1] {
            result.push(max_point.clone());
        }
        if chunk.len() > 1 {
            result.push(chunk[chunk.len() - 1].clone());
        }
    }
    result
}
pub trait PgIntervalNumber{
    fn to_f64(&self) -> f64;
}

impl PgIntervalNumber for PgInterval {
    fn to_f64(&self) -> f64{
        pg_interval_to_f64(*self)
    }
}

impl PgIntervalNumber for Option<PgInterval> {
    fn to_f64(&self) -> f64{
        self.map(pg_interval_to_f64).unwrap_or_default()
    }
}

pub fn pg_interval_to_f64(interval: PgInterval) -> f64 {
    let months_to_seconds = (interval.months as f64) * 30.0 * 86400.0;
    let days_to_seconds = (interval.days as f64) * 86400.0;
    let micros_to_seconds = (interval.microseconds as f64) / 1_000_000.0;

    months_to_seconds + days_to_seconds + micros_to_seconds
}
pub fn interval_to_duration(interval: PgInterval) -> Duration {
    let days_from_months = interval.months as i64 * 30;
    let total_days = days_from_months + interval.days as i64;
    let total_seconds = total_days * 86400;
    let total_microseconds = total_seconds * 1_000_000 + interval.microseconds;

    if total_microseconds <= 0 {
        Duration::ZERO
    } else {
        let secs = total_microseconds / 1_000_000;
        let micros = total_microseconds % 1_000_000;
        Duration::new(secs as u64, (micros * 1000) as u32)
    }
}
fn generate_lock_id() -> String {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let random_suffix: String = rand::rng()
        .sample_iter(&Alphanumeric)
        .take(6)
        .map(char::from)
        .collect();
    format!("{}-{}", timestamp, random_suffix)
}
pub async fn try_redis_lock(pool: &Pool, key: &str, ttl_secs: i64) -> Option<String> {
    let lock_value = generate_lock_id();
    let mut conn = pool.get().await.ok()?;

    let acquired: Option<String> = redis::cmd("SET")
        .arg(key)
        .arg(&lock_value)
        .arg("NX")
        .arg("EX")
        .arg(ttl_secs)
        .query_async(&mut conn)
        .await
        .ok()?;

    acquired.map(|_| lock_value)
}

pub async fn redis_key_exists(pool: &Pool, key: &str) -> bool {
    let Ok(mut conn) = pool.get().await else {
        return false;
    };
    conn.exists(key).await.unwrap_or(false)
}

pub async fn release_redis_lock(pool: &Pool, key: &str, value: &str) {
    let mut conn = match pool.get().await {
        Ok(c) => c,
        Err(_) => return,
    };

    // DELEX IFEQ deletes only when we still own the lock, so a lock that already
    // expired and was retaken by someone else survives.
    let _: RedisResult<usize> = conn.del_ex(key, ValueComparison::ifeq(value)).await;
}


pub trait IterConvert<R>: Sized {
     fn iter_into(self) -> Vec<R>;
}
impl<T, R> IterConvert<R> for Vec<T>
where 
    T: Into<R>
{
    fn iter_into(self) -> Vec<R> {
        self.into_iter().map(|e| e.into()).collect()
    }
}

pub async fn get_server(pool: &sqlx::Pool<Postgres>, cache: &FastCache, server_id_or_link: &str) -> Option<DbServer>{
    let key = format!("find_server_detail:{}", server_id_or_link);
    let func = ||
        sqlx::query_as!(DbServer, "
            SELECT server_name, s.server_id, server_ip, server_port, max_players, server_fullname, readable_link,
                   server_website, server_discord_link, server_source, game, source_by_id, timezone
            FROM server s
            LEFT JOIN server_metadata sm ON sm.server_id=s.server_id
            WHERE s.server_id=$1 OR readable_link=$1 LIMIT 1"
            , server_id_or_link)
            .fetch_one(pool);
    let data = cached_response(&key, cache, HOUR, func).await.ok();
    data.map(|e| e.result)
}

pub async fn update_online_brief(
    pool: &sqlx::Pool<Postgres>, cache: &FastCache, server_id: &str, briefs: &mut Vec<PlayerBrief>
){

    let func = || sqlx::query_as!(DbPlayerBrief, "
            WITH online AS (
              SELECT
                player_id,
                MIN(started_at) AS online_since
              FROM player_server_session
              WHERE server_id=$1 AND ended_at IS NULL
                AND CURRENT_TIMESTAMP - last_verified < INTERVAL '12 minutes'
              GROUP BY player_id
            )
            SELECT
              count(*) OVER () AS total_players,
              INTERVAL '0 seconds' AS total_playtime,
              0::int AS rank,
              p.player_id,
              p.player_name,
              p.created_at,
              online.online_since,
              lp.started_at AS \"last_played?\",
              lp.ended_at AS last_played_ended,
              lp.ended_at - lp.started_at AS last_played_duration,
              FALSE AS \"is_anonymous!\"
            FROM player p
            JOIN online
              ON online.player_id = p.player_id
            LEFT JOIN LATERAL (
              SELECT st.started_at, st.ended_at
              FROM player_server_session st
              WHERE st.player_id = p.player_id AND st.server_id=$1
              ORDER BY st.ended_at DESC NULLS LAST
              LIMIT 1
            ) lp ON true;
        ", server_id).fetch_all(pool);
    let key = format!("online_brief:{server_id}");
    if let Some(result) = cached_response(&key, cache, 5 * 60, func).await.ok(){
        let new_briefs: Vec<PlayerBrief> = result.result.iter_into();
        for player in briefs{
            let Some(found) = new_briefs.iter().find(|e| e.id==player.id) else {
                continue
            };
            (*player).online_since = found.online_since;
            (*player).last_played = found.last_played;
            (*player).last_played_ended = found.last_played_ended;
            (*player).last_played_duration = found.last_played_duration;
        }
    }else{
        tracing::warn!("Couldn't update online brief!");
    }
}

pub fn http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .connect_timeout(Duration::from_secs(2))
            .pool_max_idle_per_host(16)
            .pool_idle_timeout(Duration::from_secs(30))
            .build()
            .expect("failed to build the shared HTTP client")
    })
}

pub async fn fetch_profile(provider: &str, player_id: &i64) -> Result<ProviderResponse, ErrorCode> {
    let url = format!("{provider}/steams/pfp/{player_id}");
    let resp = http_client().get(&url).send().await.map_err(|_| ErrorCode::NotImplemented)?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(ErrorCode::NotFound);
    }
    let result = resp.json::<ProviderResponse>().await.map_err(|_| ErrorCode::InternalServerError)?;
    Ok(result)
}

pub fn is_session_id(session_id: &str) -> bool {
    Uuid::parse_str(session_id).is_ok()
}

const PFP_BACKUP_TTL: u64 = 12 * DAY;
const PFP_MISSING_TTL: u64 = DAY;

pub async fn get_profile(cache: &Arc<FastCache>, provider: &str, player_id: &i64) -> Result<ProviderResponse, ErrorCode> {
    if let Some(profile) = get_fresh_profile(cache, player_id).await {
        return Ok(profile);
    }
    if let Some(stale) = read_pfp_backup(cache, &pfp_backup_key(player_id)).await {
        let (cache, provider, player_id) = (cache.clone(), provider.to_string(), *player_id);
        tokio::spawn(async move {
            let _ = refresh_profile(&cache, &provider, &player_id).await;
        });
        return Ok(stale);
    }
    refresh_profile(cache, provider, player_id).await
}

async fn refresh_profile(cache: &FastCache, provider: &str, player_id: &i64) -> Result<ProviderResponse, ErrorCode> {
    let backup_key = pfp_backup_key(player_id);
    let missing_key = pfp_missing_key(player_id);
    let callable = || async {
        if redis_key_exists(&cache.redis_pool, &missing_key).await {
            return Err(ErrorCode::NotFound);
        }
        let profile = match fetch_profile(provider, player_id).await {
            Ok(profile) => profile,
            Err(ErrorCode::NotFound) => {
                if let Ok(mut conn) = cache.redis_pool.get().await {
                    let saved: RedisResult<()> = conn.set_ex(&missing_key, 1, PFP_MISSING_TTL).await;
                    if let Err(e) = saved {
                        tracing::warn!("Failed to store missing pfp marker {}: {}", missing_key, e);
                    }
                }
                return Err(ErrorCode::NotFound);
            }
            Err(e) => return Err(e),
        };

        if let (Ok(mut conn), Ok(json)) = (
            cache.redis_pool.get().await,
            serde_json::to_string(&profile),
        ) {
            let saved: RedisResult<()> = conn.set_ex(&backup_key, &json, PFP_BACKUP_TTL).await;
            if let Err(e) = saved {
                tracing::warn!("Failed to store pfp fallback {}: {}", backup_key, e);
            }
        }
        Ok(profile)
    };

    cached_response(&pfp_cache_key(player_id), cache, 7 * DAY, callable).await.map(|result| result.result)
}

fn pfp_cache_key(player_id: &i64) -> String {
    format!("pfp_cache:{player_id}")
}

fn pfp_backup_key(player_id: &i64) -> String {
    format!("gfl-ze-watcher:pfp_backup:{player_id}")
}

fn pfp_missing_key(player_id: &i64) -> String {
    format!("gfl-ze-watcher:pfp_missing:{player_id}")
}

const STEAM_ITEMS_URL: &str = "https://api.steampowered.com/IPlayerService/GetProfileItemsEquipped/v1/";
const STEAM_ITEMS_CDN: &str = "https://shared.fastly.steamstatic.com/community_assets/images/";
const STEAM_ITEMS_TTL: u64 = 12 * HOUR;
const STEAM_ITEMS_RETRY_TTL: u64 = 5 * 60;

/// One equipped slot; Steam sends `{}` for an empty one, so every field is optional.
#[derive(Deserialize, Default)]
#[serde(default)]
struct SteamEquippedItem {
    image_small: Option<String>,
    image_large: Option<String>,
    movie_webm: Option<String>,
    movie_mp4: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SteamEquippedItems {
    profile_background: SteamEquippedItem,
    mini_profile_background: SteamEquippedItem,
    avatar_frame: SteamEquippedItem,
    animated_avatar: SteamEquippedItem,
}

#[derive(Deserialize)]
struct SteamEquippedResponse {
    response: SteamEquippedItems,
}

fn steam_item_url(path: &Option<String>) -> Option<String> {
    path.as_deref()
        .filter(|p| !p.is_empty())
        .map(|p| format!("{STEAM_ITEMS_CDN}{p}"))
}

impl SteamEquippedItem {
    fn background(&self) -> Option<SteamProfileBackground> {
        Some(SteamProfileBackground {
            image: steam_item_url(&self.image_large)?,
            video_webm: steam_item_url(&self.movie_webm),
            video_mp4: steam_item_url(&self.movie_mp4),
        })
    }

    /// Animated avatars ship a GIF and a still in the two image slots; prefer whichever is the GIF.
    fn animated_image(&self) -> Option<String> {
        let is_gif = |p: &&String| p.ends_with(".gif");
        let gif = self.image_large.as_ref().filter(is_gif)
            .or_else(|| self.image_small.as_ref().filter(is_gif))
            .cloned();
        steam_item_url(&gif.or_else(|| self.image_large.clone()))
    }
}

async fn fetch_steam_profile_items(steam_id: i64) -> Result<SteamProfileItems, ErrorCode> {
    let resp = http_client().get(STEAM_ITEMS_URL)
        .query(&[("steamid", steam_id.to_string())])
        .send().await
        .map_err(|e| {
            tracing::warn!("Steam profile items request failed for {steam_id}: {e}");
            ErrorCode::InternalServerError
        })?;
    if !resp.status().is_success() {
        tracing::warn!("Steam profile items for {steam_id} returned {}", resp.status());
        return Err(ErrorCode::InternalServerError);
    }
    let items = resp.json::<SteamEquippedResponse>().await
        .map_err(|_| ErrorCode::InternalServerError)?
        .response;
    Ok(items.into())
}

impl From<SteamEquippedItems> for SteamProfileItems {
    fn from(items: SteamEquippedItems) -> Self {
        SteamProfileItems {
            // Despite the names, both frame images are the same size: image_small is the animated
            // PNG and image_large a still of it.
            avatar_frame: steam_item_url(&items.avatar_frame.image_small)
                .or_else(|| steam_item_url(&items.avatar_frame.image_large)),
            animated_avatar: items.animated_avatar.animated_image(),
            profile_background: items.profile_background.background(),
            mini_profile_background: items.mini_profile_background.background(),
        }
    }
}

/// The Steam cosmetics a player has equipped, cached for half a day. A failed lookup is remembered
/// for a few minutes, so while Steam is down or rate limiting, profile views don't keep asking it.
pub async fn get_steam_profile_items(cache: &FastCache, steam_id: i64) -> Result<SteamProfileItems, ErrorCode> {
    let failed_key = format!("gfl-ze-watcher:steam_items_failed:{steam_id}");
    let callable = || async {
        if redis_key_exists(&cache.redis_pool, &failed_key).await {
            return Err(ErrorCode::InternalServerError);
        }
        let items = fetch_steam_profile_items(steam_id).await;
        if items.is_err() {
            if let Ok(mut conn) = cache.redis_pool.get().await {
                let saved: RedisResult<()> = conn.set_ex(&failed_key, 1, STEAM_ITEMS_RETRY_TTL).await;
                if let Err(e) = saved {
                    tracing::warn!("Failed to store Steam items failure marker {}: {}", failed_key, e);
                }
            }
        }
        items
    };
    // v2: entries cached before frames switched to the animated image held the still.
    cached_response(&format!("steam_items:v2:{steam_id}"), cache, STEAM_ITEMS_TTL, callable)
        .await
        .map(|result| result.result)
}

async fn get_fresh_profile(cache: &FastCache, player_id: &i64) -> Option<ProviderResponse> {
    let key = pfp_cache_key(player_id);
    if let Some(val) = cache.memory.get(&key).await {
        if let Ok(profile) = serde_json::from_str(&val) {
            return Some(profile);
        }
    }
    read_through(cache, &key, &format!("gfl-ze-watcher:{key}")).await
}

pub async fn get_cached_profile(cache: &FastCache, player_id: &i64) -> Option<ProviderResponse> {
    match get_fresh_profile(cache, player_id).await {
        Some(profile) => Some(profile),
        None => read_pfp_backup(cache, &pfp_backup_key(player_id)).await,
    }
}

async fn read_pfp_backup(cache: &FastCache, backup_key: &str) -> Option<ProviderResponse> {
    let mut conn = cache.redis_pool.get().await.ok()?;
    let raw = conn.get::<_, String>(backup_key).await.ok()?;
    serde_json::from_str::<ProviderResponse>(&raw).ok()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VauffResponseData {
    #[serde(flatten)]
    maps: HashMap<String, Vec<String>>,
    #[allow(dead_code)]
    last_updated: u64,
}


#[derive(Enum)]
#[oai(rename_all = "snake_case")]
pub enum ThumbnailType{
    Small,
    Medium,
    Large,
    ExtraLarge,
}

impl Display for ThumbnailType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ThumbnailType::Small => write!(f, "small"),
            ThumbnailType::Medium => write!(f, "medium"),
            ThumbnailType::Large => write!(f, "large"),
            ThumbnailType::ExtraLarge => write!(f, "extra_large"),
        }
    }
}
#[derive(Object, Serialize, Deserialize, Clone)]
pub struct MapImage{
    pub map_name: String,
    pub game_type: String,
    small: String,
    medium: String,
    large: String,
    extra_large: String,
}
pub async fn get_map_images(cache: &FastCache) -> Vec<MapImage>{
    let resp = cached_response("map_images", cache, 7 * DAY, || fetch_map_images());
    match resp.await {
        Ok(r) => r.result,
        Err(e) => {
            tracing::error!("Fetching map images results in an error {e}");
            vec![]
        }
    }
}
pub const THRESHOLD_MAP_NAME: f32 = 0.5;

pub fn get_map_image<'a>(map_name: &'a str, map_names: &'a Vec<String>) -> Option<&'a str>{
    let mut res = fuzzy_search_threshold(map_name, &map_names, THRESHOLD_MAP_NAME);
    res.sort_by(|(_, d1), (_, d2)| d2.total_cmp(d1));
    let mut res = res.iter().filter(|(e, _)| map_name.starts_with(e));
    let Some((map_image, _)) = res.next() else {
        return None
    };
    Some(*map_image)
}

/// Steam app IDs (`<appid>` or `<appid>_<variant>`) a server can be tagged with. They are also the
/// keys of Vauff's map image list. `440` is Team Fortress 2.
pub const GAME_TYPES: &[&str] = &["730_cs2", "240", "730_csgo", "440"];
pub const BASE_URL: &str = "https://vauff.com/mapimgs";
pub async fn fetch_map_images() -> reqwest::Result<Vec<MapImage>>{
    let list_maps = format!("{BASE_URL}/list.php");

    let response: VauffResponseData = http_client()
        .get(&list_maps)
        .timeout(Duration::from_secs(20))
        .send()
        .await?
        .json()
        .await?;
    let data: Vec<MapImage> = response.maps.iter()
        .filter(|(k, _values)| GAME_TYPES.contains(&k.as_str()))
        .map(|(e, values)|
            values.into_iter()
                .map(|map_name| MapImage::new(map_name, e, e))
                .collect::<Vec<MapImage>>()
        )
        .flatten()
        .collect::<Vec<_>>();

    Ok(data)
}

/// Thumbnail source prefix for a map's Steam Workshop preview (`map_metadata.image_url`), used when
/// Vauff has no image for the map. `/thumbnails/<size>/workshop--<map>.jpg` resolves it.
pub const WORKSHOP_IMAGE_SOURCE: &str = "workshop";

impl MapImage {
    /// `source` is the thumbnail filename prefix: a Vauff game key, or [`WORKSHOP_IMAGE_SOURCE`].
    fn new(map_name: &str, game_type: &str, source: &str) -> Self {
        let url = |size: ThumbnailType| format!("/thumbnails/{size}/{source}--{map_name}.jpg");
        MapImage {
            map_name: map_name.to_string(),
            game_type: game_type.to_string(),
            small: url(ThumbnailType::Small),
            medium: url(ThumbnailType::Medium),
            large: url(ThumbnailType::Large),
            extra_large: url(ThumbnailType::ExtraLarge),
        }
    }
    /// The Workshop preview of `map_name`, for a server running `game_type`.
    pub fn workshop(map_name: &str, game_type: &str) -> Self {
        MapImage::new(map_name, game_type, WORKSHOP_IMAGE_SOURCE)
    }
    pub fn screenshot(map_name: &str, game_type: &str, image_url: &str) -> Self {
        MapImage::new(map_name, game_type, &screenshot_source(game_type, image_url))
    }
}

pub const SCREENSHOT_IMAGE_SOURCE: &str = "shot-";

fn screenshot_source(game_type: &str, image_url: &str) -> String {
    let version = sha256::digest(image_url);
    format!("{SCREENSHOT_IMAGE_SOURCE}{game_type}-{}", &version[..8])
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct ScreenshotImages(HashMap<String, HashMap<String, String>>);

impl ScreenshotImages {
    pub fn find(&self, map_name: &str, game_type: &str) -> Option<MapImage> {
        let url = self.0.get(game_type)?.get(map_name)?;
        Some(MapImage::screenshot(map_name, game_type, url))
    }
    pub fn url_for_source(&self, map_name: &str, source: &str) -> Option<&str> {
        self.0.iter().find_map(|(game, maps)| {
            let url = maps.get(map_name)?;
            (screenshot_source(game, url) == source).then_some(url.as_str())
        })
    }
}

pub async fn get_screenshot_images(pool: &sqlx::Pool<Postgres>, cache: &FastCache) -> ScreenshotImages {
    let func = || async {
        let rows = sqlx::query!("SELECT map, game, image_url FROM map_image").fetch_all(pool).await?;
        let mut images = ScreenshotImages::default();
        for row in rows {
            images.0.entry(row.game).or_default().insert(row.map, row.image_url);
        }
        Ok::<_, sqlx::Error>(images)
    };
    match cached_response("map_screenshot_images", cache, HOUR, func).await {
        Ok(r) => r.result,
        Err(e) => {
            tracing::error!("Fetching map screenshots results in an error {e}");
            ScreenshotImages::default()
        }
    }
}

/// Workshop preview URLs the scraper stored in `map_metadata.image_url`, keyed by exact map name.
pub async fn get_workshop_images(pool: &sqlx::Pool<Postgres>, cache: &FastCache) -> HashMap<String, String> {
    let func = || async {
        let rows = sqlx::query!(
            "SELECT name, image_url AS \"image_url!\" FROM map_metadata WHERE image_url IS NOT NULL AND image_url <> ''"
        ).fetch_all(pool).await?;
        Ok::<_, sqlx::Error>(rows.into_iter().map(|r| (r.name, r.image_url)).collect::<HashMap<_, _>>())
    };
    match cached_response("map_workshop_images", cache, HOUR, func).await {
        Ok(r) => r.result,
        Err(e) => {
            tracing::error!("Fetching workshop map images results in an error {e}");
            HashMap::new()
        }
    }
}

pub struct CachedResult<T>{
    pub result: T,
    pub is_new: bool,
    #[allow(dead_code)]
    pub backup: bool,
}

impl<T> CachedResult<T>{
    pub fn current_data(result: T) -> CachedResult<T>{
        CachedResult{result, backup: false, is_new: false}
    }
    pub fn backup_data(result: T) -> CachedResult<T>{
        CachedResult{result, backup: true, is_new: false}
    }
    pub fn new_data(result: T) -> CachedResult<T>{
        CachedResult{result, backup: false, is_new: true}
    }
}

#[derive(Clone)]
pub struct CacheKey{
    pub current: String,
    pub previous: Option<String>,
}

fn inflight_locks() -> &'static MokaCache<String, Arc<tokio::sync::Mutex<()>>> {
    static LOCKS: OnceLock<MokaCache<String, Arc<tokio::sync::Mutex<()>>>> = OnceLock::new();
    LOCKS.get_or_init(|| {
        MokaCache::builder()
            .max_capacity(10_000)
            .time_to_idle(Duration::from_secs(60))
            .build()
    })
}

async fn read_through<T>(cache: &FastCache, key: &str, cache_key: &str) -> Option<T>
where
    T: DeserializeOwned,
{
    let mut conn = match cache.redis_pool.get().await {
        Ok(conn) => conn,
        Err(e) => {
            tracing::warn!("Redis connection failed: {}", e);
            return None;
        }
    };
    let result_str = conn.get::<_, String>(cache_key).await.ok()?;
    cache.memory.insert(key.to_string(), result_str.clone()).await;
    match serde_json::from_str::<T>(&result_str) {
        Ok(deserialized) => Some(deserialized),
        Err(_) => {
            tracing::warn!("Redis deserialize failed: for {}", cache_key);
            None
        }
    }
}

pub async fn cached_response<T, E, F, Fut>(
    key: &str,
    cache: &FastCache,
    ttl: u64,
    callable: F,
) -> Result<CachedResult<T>, E>
where
    T: Serialize + DeserializeOwned + Send + Sync + 'static,
    F: Fn() -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let cache_key = format!("gfl-ze-watcher:{key}");

    if let Some(val) = cache.memory.get(key).await {
        tracing::debug!("Memory cache hit for {}", key);
        if let Ok(deserialized) = serde_json::from_str::<T>(&val) {
            return Ok(CachedResult::current_data(deserialized));
        }else{
            tracing::warn!("Memory deserialize failed: for {}", cache_key);
        }
    }

    if let Some(deserialized) = read_through::<T>(cache, key, &cache_key).await {
        tracing::debug!("Redis cache hit for {}", cache_key);
        return Ok(CachedResult::current_data(deserialized));
    }
    tracing::debug!("Cache miss for {}", cache_key);

    let lock = inflight_locks().get_with(cache_key.clone(), async {
        Arc::new(tokio::sync::Mutex::new(()))
    }).await;
    let _guard = lock.lock().await;

    if let Some(val) = cache.memory.get(key).await {
        if let Ok(deserialized) = serde_json::from_str::<T>(&val) {
            tracing::debug!("Coalesced onto in-flight fill for {}", cache_key);
            return Ok(CachedResult::current_data(deserialized));
        }
    }
    if let Some(deserialized) = read_through::<T>(cache, key, &cache_key).await {
        tracing::debug!("Coalesced onto in-flight fill for {}", cache_key);
        return Ok(CachedResult::current_data(deserialized));
    }

    let redis_pool = &cache.redis_pool;
    let result = callable().await?;


    if let Ok(json_value) = serde_json::to_string(&result) {
        cache.memory.insert(key.to_string(), json_value.clone()).await;
        if let Ok(mut conn) = redis_pool.get().await {
            let save: RedisResult<()> = conn.set_ex(&cache_key, &json_value, ttl).await;
            if let Err(e) = save {
                tracing::warn!("Failed to cache in Redis: {}: {}", cache_key, e);
            } else {
                tracing::debug!("Cached in Redis: {} for {} seconds", cache_key, ttl);
            }
        }
    } else {
        tracing::warn!("Failed to serialize cache {}", cache_key);
    }

    Ok(CachedResult::new_data(result))
}

pub async fn drop_cached_response(cache: &FastCache, key: &str) {
    cache.memory.invalidate(key).await;
    if let Ok(mut conn) = cache.redis_pool.get().await {
        let cache_key = format!("gfl-ze-watcher:{key}");
        let removed: RedisResult<()> = conn.del(&cache_key).await;
        if let Err(e) = removed {
            tracing::warn!("Failed to drop cached {}: {}", cache_key, e);
        }
    }
}
pub fn handle_worker_result<T>(result: WorkResult<T>, error_not_found: &str) -> Response<T>
    where T: ParseFromJSON + ToJSON + Send + Sync{
        match result {
            Ok(result) => response!(ok result),
            Err(WorkError::NotFound) => response!(err error_not_found, ErrorCode::NotFound),
            Err(WorkError::Database(_)) => response!(internal_server_error),
            Err(WorkError::Calculating) => response!(calculating),
        }
}


#[cfg(test)]
mod cached_result_tests {
    use super::CachedResult;

    #[test]
    fn the_constructors_set_distinct_flag_pairs() {
        let current = CachedResult::current_data(1);
        assert!(!current.is_new && !current.backup, "a cache hit is neither new nor a backup");

        let fresh = CachedResult::new_data(1);
        assert!(fresh.is_new && !fresh.backup, "a computed value is new and not a backup");

        let backup = CachedResult::backup_data(1);
        assert!(!backup.is_new && backup.backup, "a fallback value is a backup and not new");
    }

    #[test]
    fn the_result_is_carried_through_untouched() {
        assert_eq!(CachedResult::new_data("payload").result, "payload");
        assert_eq!(CachedResult::backup_data("payload").result, "payload");
        assert_eq!(CachedResult::current_data("payload").result, "payload");
    }
}

#[cfg(test)]
mod map_image_tests {
    use super::{MapImage, ScreenshotImages};
    use std::collections::HashMap;

    fn screenshots(url: &str) -> ScreenshotImages {
        let maps = HashMap::from([("ze_example_v1".to_string(), url.to_string())]);
        ScreenshotImages(HashMap::from([("440".to_string(), maps)]))
    }

    #[test]
    fn screenshots_only_match_their_own_game() {
        let images = screenshots("https://cdn.example.com/a.jpg");
        assert_eq!(images.find("ze_example_v1", "440").unwrap().game_type, "440");
        assert!(images.find("ze_example_v1", "730_cs2").is_none());
        assert!(images.find("ze_example_v2", "440").is_none());
    }

    #[test]
    fn replacing_a_screenshot_changes_its_thumbnail_name() {
        let old = screenshots("https://cdn.example.com/a.jpg");
        let new = screenshots("https://cdn.example.com/b.jpg");
        let old_url = old.find("ze_example_v1", "440").unwrap().small;
        let new_url = new.find("ze_example_v1", "440").unwrap().small;
        assert_ne!(old_url, new_url);

        let filename = new_url.strip_prefix("/thumbnails/small/").unwrap();
        let (source, name) = filename.split_once("--").unwrap();
        assert_eq!(name, "ze_example_v1.jpg");
        assert_eq!(new.url_for_source("ze_example_v1", source), Some("https://cdn.example.com/b.jpg"));
        assert_eq!(old.url_for_source("ze_example_v1", source), None);
    }

    #[test]
    fn workshop_images_point_at_the_workshop_thumbnail_source() {
        let image = MapImage::workshop("ze_example_v1", "440");
        assert_eq!(image.game_type, "440");
        assert_eq!(image.small, "/thumbnails/small/workshop--ze_example_v1.jpg");
        assert_eq!(image.extra_large, "/thumbnails/extra_large/workshop--ze_example_v1.jpg");
    }

    #[test]
    fn vauff_images_keep_the_game_prefix() {
        let image = MapImage::new("ze_example_v1", "730_cs2", "730_cs2");
        assert_eq!(image.medium, "/thumbnails/medium/730_cs2--ze_example_v1.jpg");
        assert_eq!(image.large, "/thumbnails/large/730_cs2--ze_example_v1.jpg");
    }
}

#[cfg(test)]
mod anonymizer_tests {
    use super::{visibility_allows, BriefAnonymizer};
    use crate::api_models::players::PlayerDetailSession;
    use chrono::Utc;

    fn session(id: &str, name: &str, anonymized: bool) -> PlayerDetailSession {
        PlayerDetailSession {
            id: id.to_string(),
            session_id: format!("session-{id}"),
            name: name.to_string(),
            started_at: Utc::now(),
            ended_at: None,
            is_anonymous: anonymized,
            hidden_from_others: false,
        }
    }

    fn anonymizer(reveal_all: bool, viewer_ids: &[&str]) -> BriefAnonymizer {
        BriefAnonymizer {
            reveal_all,
            viewer_player_ids: viewer_ids.iter().map(|id| (*id).to_string()).collect(),
            server_id: None,
        }
    }

    #[test]
    fn an_anonymous_viewer_sees_anonymized_players_masked() {
        let mut rows = vec![session("111", "RealName", true), session("222", "Public", false)];
        anonymizer(false, &[]).apply_flags(&mut rows);

        assert_eq!(rows[0].name, "Anonymous", "an opted-out player's name must not reach a stranger");
        assert!(rows[0].is_anonymous, "the masked row still reports itself as anonymous");
        assert!(rows[0].hidden_from_others, "and as hidden from the public");
        assert_eq!(rows[1].name, "Public", "a player who never opted out is untouched");
        assert!(!rows[1].is_anonymous);
        assert!(!rows[1].hidden_from_others, "a public player is not hidden from anyone");
    }

    #[test]
    fn a_player_always_sees_their_own_name() {
        let mut rows = vec![session("111", "RealName", true)];
        anonymizer(false, &["111"]).apply_flags(&mut rows);

        assert_eq!(rows[0].name, "RealName", "you are never anonymised to yourself");
        assert!(!rows[0].is_anonymous, "and the row is not flagged as masked");
        assert!(
            rows[0].hidden_from_others,
            "but you must still be told the name is hidden, or the anonymize toggle looks broken"
        );
    }

    #[test]
    fn reveal_all_unmasks_every_row() {
        let mut rows = vec![session("111", "RealName", true)];
        anonymizer(true, &["999"]).apply_flags(&mut rows);

        assert_eq!(rows[0].name, "RealName");
        assert!(!rows[0].is_anonymous);
        assert!(rows[0].hidden_from_others, "an admin is told the public cannot see this name");
    }

    #[test]
    fn masking_replaces_the_player_and_session_ids() {
        let mut rows = vec![session("111", "RealName", true)];
        anonymizer(false, &[]).apply_flags(&mut rows);

        assert_ne!(rows[0].id, "111", "a masked row must not carry the real SteamID");
        assert_ne!(rows[0].session_id, "session-111", "nor a session id that leads back to it");
    }

    #[test]
    fn a_player_sees_an_anonymized_linked_player_row() {
        let mut rows = vec![session("linked-id", "RealName", true)];
        anonymizer(false, &["canonical-id", "linked-id"]).apply_flags(&mut rows);

        assert_eq!(rows[0].name, "RealName");
        assert!(!rows[0].is_anonymous);
        assert!(rows[0].hidden_from_others);
    }

    #[test]
    fn retain_visible_settles_both_flags_on_the_rows_it_keeps() {
        let mut rows = vec![
            session("111", "RealName", true),
            session("222", "Public", false),
            session("333", "Stranger", true),
        ];
        anonymizer(false, &["111"]).retain_flags(&mut rows);

        assert_eq!(rows.len(), 2, "the row the viewer may not see is dropped entirely");
        assert_eq!(rows[0].name, "RealName");
        assert!(!rows[0].is_anonymous, "a kept row is never reported as masked");
        assert!(rows[0].hidden_from_others, "but it is still hidden from the public");
        assert!(!rows[1].is_anonymous);
        assert!(!rows[1].hidden_from_others);
    }

    #[tokio::test]
    async fn an_unreadable_lookup_is_an_error_not_a_masked_page() {
        let app = crate::workers::test_support::fake_app_data();
        let mut rows = vec![session("111", "RealName", false)];

        let result = anonymizer(false, &[]).apply(&app, &mut rows).await;

        assert!(
            result.is_err(),
            "a masked 200 gets cached by nginx and Next, so a failed lookup must surface as an error"
        );
    }

    #[test]
    fn community_visibility_has_the_expected_privilege_order() {
        assert!(visibility_allows(false, "111", None, false, false));
        assert!(visibility_allows(true, "111", Some(111), false, false));
        assert!(visibility_allows(true, "111", Some(999), true, false));
        assert!(visibility_allows(true, "111", Some(999), false, true));
        assert!(!visibility_allows(true, "111", Some(999), false, false));
        assert!(!visibility_allows(true, "111", None, false, false));
    }
}

#[cfg(test)]
mod steam_items_tests {
    use super::{SteamEquippedResponse, STEAM_ITEMS_CDN};
    use crate::api_models::players::SteamProfileItems;

    fn parse(json: &str) -> SteamProfileItems {
        serde_json::from_str::<SteamEquippedResponse>(json).unwrap().response.into()
    }

    #[test]
    fn empty_slots_are_null() {
        let items = parse(r#"{"response":{"profile_background":{},"mini_profile_background":{},
            "avatar_frame":{},"animated_avatar":{},"profile_modifier":{},"steam_deck_keyboard_skin":{}}}"#);
        assert!(items.avatar_frame.is_none());
        assert!(items.animated_avatar.is_none());
        assert!(items.profile_background.is_none());
        assert!(items.mini_profile_background.is_none());
    }

    #[test]
    fn equipped_slots_become_cdn_urls() {
        // Trimmed from a real GetProfileItemsEquipped response.
        let items = parse(r#"{"response":{
            "profile_background":{"communityitemid":"1","image_large":"items/1675200/bg.jpg","item_class":3,
                "movie_webm":"items/1675200/bg.webm","movie_mp4":"items/1675200/bg.mp4"},
            "mini_profile_background":{"image_large":"items/534380/mini.jpg"},
            "avatar_frame":{"image_small":"items/1675200/frame_anim.png","image_large":"items/1675200/frame_still.png"},
            "animated_avatar":{"image_small":"items/2861690/still.jpg","image_large":"items/2861690/anim.gif"},
            "profile_modifier":{"profile_colors":[{"style_name":"x","color":"rgba(0, 0, 0, 1)"}]}}}"#);
        let url = |p: &str| format!("{STEAM_ITEMS_CDN}{p}");

        assert_eq!(items.avatar_frame, Some(url("items/1675200/frame_anim.png")));
        assert_eq!(items.animated_avatar, Some(url("items/2861690/anim.gif")));
        let bg = items.profile_background.unwrap();
        assert_eq!(bg.image, url("items/1675200/bg.jpg"));
        assert_eq!(bg.video_webm, Some(url("items/1675200/bg.webm")));
        assert_eq!(bg.video_mp4, Some(url("items/1675200/bg.mp4")));
        let mini = items.mini_profile_background.unwrap();
        assert_eq!(mini.image, url("items/534380/mini.jpg"));
        assert_eq!(mini.video_webm, None);
    }

    #[test]
    fn animated_avatar_prefers_the_gif() {
        let items = parse(r#"{"response":{"animated_avatar":
            {"image_small":"items/1/anim.gif","image_large":"items/1/still.jpg"}}}"#);
        assert_eq!(items.animated_avatar, Some(format!("{STEAM_ITEMS_CDN}items/1/anim.gif")));
    }

    #[test]
    fn avatar_frame_falls_back_to_the_still() {
        let items = parse(r#"{"response":{"avatar_frame":{"image_large":"items/1/frame_still.png"}}}"#);
        assert_eq!(items.avatar_frame, Some(format!("{STEAM_ITEMS_CDN}items/1/frame_still.png")));
    }
}
