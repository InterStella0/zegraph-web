use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::future::Future;
use std::io::Cursor;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use futures::stream::BoxStream;
use futures::{StreamExt, TryFutureExt};
use image::imageops::{FilterType};
use poem::web::{Data};
use poem_openapi::{ApiResponse, Object, OpenApi};
use poem_openapi::param::{Path, Query};
use poem_openapi::payload::{Binary, EventStream, Json};
use redis::AsyncCommands;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::fs;
use tokio::net::TcpStream;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::{OwnedSemaphorePermit, RwLock, Semaphore};
use tokio::time::{interval, timeout};
use crate::{or_ise, response, AppData, FastCache};
use crate::core::utils::*;
use crate::api_models::common::*;
use crate::api_models::misc::{Announcement, DiscordMembers};
use crate::models::admins::{DbAnnouncement, DbDiscordMembers};
use sqlx::types::time::OffsetDateTime;
use crate::models::admins::AnnouncementTypeState;
use crate::models::sitemaps::*;
use crate::workers::job::{QUEUE_HEAVY, QUEUE_LIGHT};
use crate::routers::ApiTags;
use crate::core::slot_watch::{issue_ticket, read_ticket, valid_client_id, SlotEvent, MAX_SLOT_CLIENTS, SLOT_STREAM_JITTER_MS, SLOT_STREAM_LIFETIME};
use rand::{rng, RngExt};

extern crate rust_fuzzy_search;

const HEALTH_CHECK_TIMEOUT: Duration = Duration::from_secs(2);

const TRAFFIC_TOP_N: usize = 10;

const QGIS_FASTCGI_PORT: u16 = 9993;
const QGIS_WMS_TIMEOUT: Duration = Duration::from_secs(3);
const HEALTH_REFRESH_INTERVAL: Duration = Duration::from_secs(30);
const GRAPH_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Object, Serialize)]
struct SitemapServer {
    server_id: String,
    readable_link: Option<String>,
}

#[derive(Object, Serialize)]
struct SitemapMap {
    server_id: String,
    server_readable_link: Option<String>,
    map_name: String,
    last_played: Option<String>,
}

#[derive(Object, Serialize)]
struct SitemapPlayer {
    server_id: String,
    server_readable_link: Option<String>,
    player_id: String,
    recent_online: Option<String>,
}

#[derive(Object, Serialize)]
struct SitemapData {
    servers: Vec<SitemapServer>,
    maps: Vec<SitemapMap>,
    players: Vec<SitemapPlayer>,
}

#[derive(Object, Clone)]
struct DependencyHealth {
    /// "up" | "down"
    status: String,
    latency_ms: Option<u64>,
    error: Option<String>,
}

impl DependencyHealth {
    fn up(latency: Duration) -> Self {
        Self { status: "up".to_string(), latency_ms: Some(latency.as_millis() as u64), error: None }
    }
    fn down(error: impl Display) -> Self {
        Self { status: "down".to_string(), latency_ms: None, error: Some(error.to_string()) }
    }
    fn is_up(&self) -> bool {
        self.status == "up"
    }
}

#[derive(Object, Clone)]
struct QgisHealth {
    status: String,
    latency_ms: Option<u64>,
    error: Option<String>,
    wms: Option<DependencyHealth>,
}

impl QgisHealth {
    fn down(error: impl Display) -> Self {
        Self {
            status: "down".to_string(),
            latency_ms: None,
            error: Some(error.to_string()),
            wms: None,
        }
    }
}

#[derive(Object, Clone)]
struct QueueHealth {
    heavy: Option<i64>,
    light: Option<i64>,
    completed_heavy: Option<i64>,
    completed_light: Option<i64>,
}

#[derive(Object, Clone)]
struct EndpointStat {
    endpoint: String,
    served: i64,
    average_ms: f64,
}

#[derive(Object, Clone)]
struct TrafficHealth {
    served: i64,
    average_ms: f64,
    since: Option<i64>,
    busiest: Vec<EndpointStat>,
}

#[derive(Object, Clone, Debug, PartialEq)]
struct AvgGraphPoint {
    timestamp: i64,
    value: Option<f64>,
    count: Option<i64>,
}

#[derive(Object, Clone)]
struct IAmOkie{
    response: String,
    postgres: DependencyHealth,
    redis: DependencyHealth,
    queues: QueueHealth,
    qgis: QgisHealth,
    traffic: Option<TrafficHealth>,
    avg_graph: Option<Vec<AvgGraphPoint>>,
}

struct OperationalHealth {
    postgres: DependencyHealth,
    redis: DependencyHealth,
    queues: QueueHealth,
    qgis: QgisHealth,
    traffic: Option<TrafficHealth>,
}

pub(crate) struct HealthMonitor {
    snapshot: RwLock<IAmOkie>,
}

#[derive(Object, Clone, Debug, Serialize, Deserialize)]
pub struct NewRowEvent {
    pub channel: String,
    pub payload: String,
}

#[derive(Deserialize)]
struct PlayerActivityPayload {
    player_id: String,
    server_id: String,
    event_name: Option<String>,
}

pub(crate) const LIVE_EVENT_CHANNELS: [&str; 5] = [
    "player_activity", "map_changed", "map_update", "infraction_new", "infraction_update",
];

const HIDDEN_PLAYER_EVENTS: [&str; 2] = ["geolocate", "location"];

const LIVE_EVENT_BUFFER: usize = 256;

const LIVE_EVENT_HISTORY_KEY: &str = "gfl-ze-watcher:live-events:history";
const LIVE_EVENT_HISTORY_SIZE: isize = 2000;

const MAX_SSE_CLIENTS: usize = 512;

pub(crate) struct LiveEventHub {
    events: broadcast::Sender<NewRowEvent>,
    clients: Arc<Semaphore>,
}

impl LiveEventHub {
    pub(crate) fn new() -> Self {
        let (events, _) = broadcast::channel(LIVE_EVENT_BUFFER);
        Self { events, clients: Arc::new(Semaphore::new(MAX_SSE_CLIENTS)) }
    }

    pub(crate) fn publisher(&self) -> broadcast::Sender<NewRowEvent> {
        self.events.clone()
    }
}

/// The player an event is about, and the server when the event names one.
fn event_player(event: &NewRowEvent) -> Option<(Option<String>, String)> {
    match event.channel.as_str() {
        "player_activity" => serde_json::from_str::<PlayerActivityPayload>(&event.payload)
            .ok()
            .map(|activity| (Some(activity.server_id), activity.player_id)),
        "infraction_new" | "infraction_update" => {
            let row = serde_json::from_str::<serde_json::Value>(&event.payload).ok()?;
            let payload = row.get("payload")?;
            let player_id = payload.pointer("/player/gs_id")
                .or_else(|| payload.get("steam64_id"))
                .and_then(|id| match id {
                    serde_json::Value::String(id) => Some(id.clone()),
                    serde_json::Value::Number(id) => Some(id.to_string()),
                    _ => None,
                })?;
            let server_id = payload.get("server_id").and_then(|id| id.as_str()).map(str::to_string);
            Some((server_id, player_id))
        }
        _ => None,
    }
}

/// Without a server, the player is hidden if they are anonymized in any community.
async fn event_player_hidden(app: &AppData, server_id: Option<&str>, player_id: &str) -> bool {
    match server_id {
        Some(server_id) => is_player_activity_anonymized(app, server_id, player_id).await,
        None => anonymized_player_ids(app, None, &[player_id.to_string()]).await.map_or(true, |hidden| !hidden.is_empty()),
    }
}

pub(crate) async fn should_forward_live_event(app: &AppData, event: &NewRowEvent) -> bool {
    if event.channel == "player_activity" {
        let Ok(activity) = serde_json::from_str::<PlayerActivityPayload>(&event.payload) else {
            return false;
        };
        if activity.event_name.as_deref().is_some_and(|name| HIDDEN_PLAYER_EVENTS.contains(&name)) {
            return false;
        }
    }
    match event_player(event) {
        Some((server_id, player_id)) => !event_player_hidden(app, server_id.as_deref(), &player_id).await,
        None => !matches!(event.channel.as_str(), "player_activity" | "infraction_new" | "infraction_update"),
    }
}

/// History was filtered when it was recorded, so anonymization is checked again on every read:
/// a player who turns it on disappears from history immediately instead of when their events
/// roll off.
async fn drop_anonymized_history(app: &AppData, events: Vec<NewRowEvent>) -> Vec<NewRowEvent> {
    let players: HashSet<(Option<String>, String)> = events.iter().filter_map(event_player).collect();
    let hidden: HashSet<(Option<String>, String)> = futures::stream::iter(players)
        .map(|(server_id, player_id)| async move {
            event_player_hidden(app, server_id.as_deref(), &player_id).await
                .then_some((server_id, player_id))
        })
        .buffer_unordered(16)
        .filter_map(|player| async move { player })
        .collect()
        .await;

    events.into_iter()
        .filter(|event| event_player(event).is_none_or(|player| !hidden.contains(&player)))
        .collect()
}

/// Keeps the newest events in a capped Redis list so `/live` can show what happened before
/// the visitor connected.
pub(crate) async fn record_live_event(cache: &FastCache, event: &NewRowEvent) {
    let Ok(json) = serde_json::to_string(event) else {
        return;
    };
    let Ok(mut conn) = cache.redis_pool.get().await else {
        tracing::warn!("Failed to reach redis to record a live event");
        return;
    };
    let saved: redis::RedisResult<()> = redis::pipe()
        .lpush(LIVE_EVENT_HISTORY_KEY, &json).ignore()
        .ltrim(LIVE_EVENT_HISTORY_KEY, 0, LIVE_EVENT_HISTORY_SIZE - 1).ignore()
        .query_async(&mut *conn)
        .await;
    if let Err(e) = saved {
        tracing::warn!("Failed to record live event: {e}");
    }
}

#[derive(ApiResponse)]
pub enum LiveEventHistoryResponse {
    #[oai(status = 200)]
    Ok(
        Json<ResponseObject<Vec<NewRowEvent>>>,
        #[oai(header = "Cache-Control")] String,
    ),
}

#[derive(ApiResponse)]
pub enum LiveEventResponse {
    #[oai(status = 200)]
    Stream(
        EventStream<BoxStream<'static, NewRowEvent>>,
        #[oai(header = "Cache-Control")] String,
        #[oai(header = "X-Accel-Buffering")] String,
    ),
    #[oai(status = 503)]
    TooManyClients,
}

#[derive(ApiResponse)]
enum SlotCloseResponse {
    #[oai(status = 204)]
    Closed,
}

#[derive(Object)]
pub struct SlotTicket {
    pub ticket: String,
}

#[derive(ApiResponse)]
pub enum SlotEventResponse {
    #[oai(status = 200)]
    Stream(
        EventStream<BoxStream<'static, SlotEvent>>,
        #[oai(header = "Cache-Control")] String,
        #[oai(header = "X-Accel-Buffering")] String,
    ),
    /// The server has no address on record, so it cannot be queried.
    #[oai(status = 404)]
    NoAddress,
    #[oai(status = 503)]
    TooManyClients,
}

#[derive(ApiResponse)]
pub enum JpegResponse {
    #[oai(status = 200, content_type = "image/jpeg")]
    Ok(Binary<Vec<u8>>),
    #[oai(status = 404)]
    NotFound,
}

enum ThumbnailError{
    FetchUrlError(String),
    ImageGeneratorError(String),
}

impl Display for ThumbnailError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ThumbnailError::FetchUrlError(err)
            | ThumbnailError::ImageGeneratorError(err) => write!(f, "{err}"),

        }
    }
}

fn merge_into(target: &mut HashMap<String, i64>, bucket: HashMap<String, i64>) {
    for (key, value) in bucket {
        *target.entry(key).or_insert(0) += value;
    }
}

async fn read_recent_window(
    conn: &mut impl redis::aio::ConnectionLike,
) -> redis::RedisResult<(HashMap<String, i64>, HashMap<String, i64>)> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let minute = now / 60;

    let mut pipe = redis::pipe();
    for offset in 0..TRAFFIC_WINDOW_MINUTES {
        let (count_key, duration_key) = metrics_bucket_keys(minute.saturating_sub(offset));
        pipe.hgetall(count_key).hgetall(duration_key);
    }

    let replies: Vec<HashMap<String, i64>> = pipe.query_async(conn).await?;
    let mut counts = HashMap::new();
    let mut durations = HashMap::new();
    for (index, bucket) in replies.into_iter().enumerate() {
        if index % 2 == 0 {
            merge_into(&mut counts, bucket);
        } else {
            merge_into(&mut durations, bucket);
        }
    }
    Ok((counts, durations))
}

fn mean_ms(counts: &HashMap<String, i64>, durations: &HashMap<String, i64>, key: &str) -> Option<f64> {
    let served = counts.get(key).copied().filter(|served| *served > 0)?;
    Some(durations.get(key).copied().unwrap_or(0) as f64 / served as f64 / 1000.0)
}

fn overall_mean_ms(counts: &HashMap<String, i64>, durations: &HashMap<String, i64>) -> Option<f64> {
    let counted = || counts.iter().filter(|(_, served)| **served > 0);

    let served: i64 = counted().map(|(_, served)| *served).sum();
    if served <= 0 {
        return None;
    }
    let total_micros: i64 = counted()
        .filter_map(|(key, _)| durations.get(key))
        .sum();
    Some(total_micros as f64 / served as f64 / 1000.0)
}

fn summarize_traffic(
    counts: HashMap<String, i64>,
    durations: HashMap<String, i64>,
    recent_counts: HashMap<String, i64>,
    recent_durations: HashMap<String, i64>,
    since: Option<i64>,
) -> TrafficHealth {
    let mut busiest: Vec<EndpointStat> = counts.iter()
        .filter(|(_, served)| **served > 0)
        .map(|(endpoint, served)| EndpointStat {
            endpoint: endpoint.clone(),
            served: *served,
            average_ms: mean_ms(&recent_counts, &recent_durations, endpoint)
                .or_else(|| mean_ms(&counts, &durations, endpoint))
                .unwrap_or(0.0),
        })
        .collect();
    busiest.sort_by(|a, b| b.served.cmp(&a.served).then_with(|| a.endpoint.cmp(&b.endpoint)));

    let served: i64 = busiest.iter().map(|e| e.served).sum();
    let average_ms = overall_mean_ms(&recent_counts, &recent_durations)
        .or_else(|| overall_mean_ms(&counts, &durations))
        .unwrap_or(0.0);
    busiest.truncate(TRAFFIC_TOP_N);

    TrafficHealth { served, average_ms, since, busiest }
}

fn avg_graph_bucket_window(bucket: u64) -> Vec<u64> {
    let start = bucket.saturating_sub(AVG_GRAPH_BUCKETS - 1);
    (start..=bucket).collect()
}

fn current_avg_graph_bucket() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() / AVG_GRAPH_BUCKET_SECS)
        .unwrap_or(0)
}

async fn fetch_graph_buckets(cache: &FastCache, buckets: &[u64]) -> Result<Vec<AvgGraphPoint>, String> {
    if buckets.is_empty() {
        return Ok(Vec::new());
    }

    let timestamps: Vec<i64> = buckets.iter().map(|&b| (b * AVG_GRAPH_BUCKET_SECS) as i64).collect();
    let count_keys: Vec<String> = buckets.iter().map(|&b| overall_metric_keys(b).0).collect();
    let duration_keys: Vec<String> = buckets.iter().map(|&b| overall_metric_keys(b).1).collect();

    let query = async {
        let mut conn = cache.redis_pool.get().await.map_err(|e| e.to_string())?;
        let (counts, durations): (Vec<Option<i64>>, Vec<Option<i64>>) = redis::pipe()
            .cmd("MGET")
            .arg(count_keys)
            .cmd("MGET")
            .arg(duration_keys)
            .query_async(&mut *conn)
            .await
            .map_err(|e| e.to_string())?;
        Ok::<_, String>((counts, durations))
    };

    let (counts, durations) = timeout(HEALTH_CHECK_TIMEOUT, query)
        .await
        .map_err(|_| "timed out".to_string())??;
    Ok(build_avg_graph(&timestamps, &counts, &durations))
}

async fn load_full_graph(cache: &FastCache) -> Result<Vec<AvgGraphPoint>, String> {
    fetch_graph_buckets(cache, &avg_graph_bucket_window(current_avg_graph_bucket())).await
}

fn build_avg_graph(
    timestamps: &[i64],
    counts: &[Option<i64>],
    durations: &[Option<i64>],
) -> Vec<AvgGraphPoint> {
    timestamps.iter().zip(counts.iter()).zip(durations.iter()).map(|((&timestamp, count), duration)| {
        let served = count.filter(|c| *c > 0);
        AvgGraphPoint {
            timestamp,
            value: served.map(|count| duration.unwrap_or(0) as f64 / count as f64 / 1000.0),
            count: served,
        }
    }).collect()
}

fn merge_graph_refresh(existing: &mut Vec<AvgGraphPoint>, refreshed: Vec<AvgGraphPoint>) -> bool {
    let (Some(last), Some(first)) = (existing.last(), refreshed.first()) else {
        return false;
    };
    if last.timestamp != first.timestamp {
        return false;
    }
    if refreshed.windows(2).any(|points| {
        points[1].timestamp != points[0].timestamp + AVG_GRAPH_BUCKET_SECS as i64
    }) {
        return false;
    }

    let Some(active_point) = existing.last_mut() else {
        return false;
    };
    *active_point = first.clone();
    for point in refreshed.into_iter().skip(1) {
        existing.push(point);
    }

    if existing.len() > AVG_GRAPH_BUCKETS as usize {
        let excess = existing.len() - AVG_GRAPH_BUCKETS as usize;
        existing.drain(..excess);
    }
    true
}

fn graph_refresh_buckets(last_bucket: Option<u64>, current_bucket: u64) -> Option<Vec<u64>> {
    let last_bucket = last_bucket?;
    if current_bucket < last_bucket
        || current_bucket.saturating_sub(last_bucket) >= AVG_GRAPH_BUCKETS
    {
        return None;
    }
    Some((last_bucket..=current_bucket).collect())
}

async fn run_periodically<F, Fut>(cadence: Duration, mut refresh: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = ()>,
{
    let mut ticker = interval(cadence);
    ticker.tick().await;
    loop {
        ticker.tick().await;
        refresh().await;
    }
}

impl HealthMonitor {
    pub(crate) async fn initialize(pool: Arc<sqlx::Pool<sqlx::Postgres>>, cache: Arc<FastCache>) -> Arc<Self> {
        let (operational, graph) = tokio::join!(
            Self::collect_operational(&pool, &cache),
            load_full_graph(&cache),
        );
        let graph = match graph {
            Ok(graph) => Some(graph),
            Err(error) => {
                tracing::warn!("Initial health graph load failed: {error}");
                None
            }
        };
        let response = if operational.postgres.is_up() && operational.redis.is_up() {
            "ok"
        } else {
            "degraded"
        };

        Arc::new(Self {
            snapshot: RwLock::new(IAmOkie {
                response: response.to_string(),
                postgres: operational.postgres,
                redis: operational.redis,
                queues: operational.queues,
                qgis: operational.qgis,
                traffic: operational.traffic,
                avg_graph: graph,
            }),
        })
    }

    pub(crate) fn unavailable() -> Arc<Self> {
        Arc::new(Self {
            snapshot: RwLock::new(IAmOkie {
                response: "degraded".to_string(),
                postgres: DependencyHealth::down("not initialized"),
                redis: DependencyHealth::down("not initialized"),
                queues: Self::unknown_queues(),
                qgis: QgisHealth::down("not initialized"),
                traffic: None,
                avg_graph: None,
            }),
        })
    }

    pub(crate) fn spawn(self: &Arc<Self>, pool: Arc<sqlx::Pool<sqlx::Postgres>>, cache: Arc<FastCache>) {
        let operational_monitor = self.clone();
        let operational_pool = pool.clone();
        let operational_cache = cache.clone();
        tokio::spawn(run_periodically(HEALTH_REFRESH_INTERVAL, move || {
            let monitor = operational_monitor.clone();
            let pool = operational_pool.clone();
            let cache = operational_cache.clone();
            async move { monitor.refresh_operational(&pool, &cache).await }
        }));

        let graph_monitor = self.clone();
        tokio::spawn(run_periodically(GRAPH_REFRESH_INTERVAL, move || {
            let monitor = graph_monitor.clone();
            let cache = cache.clone();
            async move { monitor.refresh_graph(&cache).await }
        }));
    }

    async fn current(&self) -> IAmOkie {
        self.snapshot.read().await.clone()
    }

    async fn refresh_operational(&self, pool: &sqlx::Pool<sqlx::Postgres>, cache: &FastCache) {
        let operational = Self::collect_operational(pool, cache).await;
        let response = if operational.postgres.is_up() && operational.redis.is_up() {
            "ok"
        } else {
            "degraded"
        };

        let mut snapshot = self.snapshot.write().await;
        snapshot.response = response.to_string();
        snapshot.postgres = operational.postgres;
        snapshot.redis = operational.redis;
        snapshot.queues = operational.queues;
        snapshot.qgis = operational.qgis;
        snapshot.traffic = operational.traffic;
    }

    async fn refresh_graph(&self, cache: &FastCache) {
        let current_bucket = current_avg_graph_bucket();
        let last_bucket = self.snapshot.read().await.avg_graph.as_ref()
            .and_then(|graph| graph.last())
            .map(|point| point.timestamp as u64 / AVG_GRAPH_BUCKET_SECS);

        let Some(buckets) = graph_refresh_buckets(last_bucket, current_bucket) else {
            match load_full_graph(cache).await {
                Ok(graph) => self.snapshot.write().await.avg_graph = Some(graph),
                Err(error) => tracing::warn!("Health graph reload failed: {error}"),
            }
            return;
        };

        let refreshed = match fetch_graph_buckets(cache, &buckets).await {
            Ok(refreshed) => refreshed,
            Err(error) => {
                tracing::warn!("Health graph incremental refresh failed: {error}");
                return;
            }
        };

        let mut snapshot = self.snapshot.write().await;
        let merged = snapshot.avg_graph.as_mut()
            .map(|graph| merge_graph_refresh(graph, refreshed))
            .unwrap_or(false);
        if !merged {
            drop(snapshot);
            match load_full_graph(cache).await {
                Ok(graph) => self.snapshot.write().await.avg_graph = Some(graph),
                Err(error) => tracing::warn!("Health graph recovery reload failed: {error}"),
            }
        }
    }

    async fn collect_operational(pool: &sqlx::Pool<sqlx::Postgres>, cache: &FastCache) -> OperationalHealth {
        let (postgres, (redis, queues, traffic), qgis) = tokio::join!(
            Self::check_postgres(pool),
            Self::check_redis(cache),
            Self::check_qgis(),
        );
        OperationalHealth { postgres, redis, queues, qgis, traffic }
    }

    fn unknown_queues() -> QueueHealth {
        QueueHealth {
            heavy: None,
            light: None,
            completed_heavy: None,
            completed_light: None,
        }
    }

    async fn check_qgis() -> QgisHealth {
        let host = get_env_default("QGIS_HOST").unwrap_or_else(|| "qgis-server".to_string());
        let addr = format!("{host}:{QGIS_FASTCGI_PORT}");

        let started = Instant::now();
        match timeout(HEALTH_CHECK_TIMEOUT, TcpStream::connect(&addr)).await {
            Ok(Ok(_)) => {},
            Ok(Err(e)) => return QgisHealth::down(e),
            Err(_) => return QgisHealth::down("timed out"),
        }

        QgisHealth {
            status: "up".to_string(),
            latency_ms: Some(started.elapsed().as_millis() as u64),
            error: None,
            wms: Self::check_qgis_wms().await,
        }
    }

    async fn check_qgis_wms() -> Option<DependencyHealth> {
        let base = get_env_default("QGIS_WMS_URL").filter(|u| !u.trim().is_empty())?;
        let url = format!("{base}?SERVICE=WMS&REQUEST=GetCapabilities");

        let started = Instant::now();
        let probe = async {
            let resp = http_client().get(&url).send().await.map_err(|e| e.to_string())?;
            let status = resp.status();
            if !status.is_success() {
                return Err(format!("HTTP {status}"));
            }
            let body = resp.text().await.map_err(|e| e.to_string())?;
            if !body.contains("<WMS_Capabilities") {
                return Err("response was not a WMS capabilities document".to_string());
            }
            Ok(())
        };

        Some(match timeout(QGIS_WMS_TIMEOUT, probe).await {
            Ok(Ok(())) => DependencyHealth::up(started.elapsed()),
            Ok(Err(e)) => DependencyHealth::down(e),
            Err(_) => DependencyHealth::down("timed out"),
        })
    }

    async fn check_postgres(pool: &sqlx::Pool<sqlx::Postgres>) -> DependencyHealth {
        let started = Instant::now();
        match timeout(HEALTH_CHECK_TIMEOUT, sqlx::query("SELECT 1").execute(pool)).await {
            Ok(Ok(_)) => DependencyHealth::up(started.elapsed()),
            Ok(Err(e)) => DependencyHealth::down(e),
            Err(_) => DependencyHealth::down("timed out"),
        }
    }

    async fn check_redis(cache: &FastCache) -> (DependencyHealth, QueueHealth, Option<TrafficHealth>) {
        let started = Instant::now();
        let probe = async {
            let mut conn = cache.redis_pool.get().await.map_err(|e| e.to_string())?;
            redis::cmd("PING").query_async::<String>(&mut *conn).await.map_err(|e| e.to_string())?;
            let latency = started.elapsed();

            let (heavy, light, counts, durations, since, jobs): (
                i64,
                i64,
                HashMap<String, i64>,
                HashMap<String, i64>,
                Option<i64>,
                HashMap<String, i64>,
            ) = redis::pipe()
                .llen(QUEUE_HEAVY)
                .llen(QUEUE_LIGHT)
                .hgetall(METRICS_COUNT_KEY)
                .hgetall(METRICS_DURATION_KEY)
                .get(METRICS_SINCE_KEY)
                .hgetall(METRICS_JOBS_KEY)
                .query_async(&mut *conn)
                .await
                .map_err(|e| e.to_string())?;
            let (recent_counts, recent_durations) = read_recent_window(&mut *conn)
                .await.map_err(|e| e.to_string())?;

            Ok::<_, String>((latency, heavy, light, counts, durations, recent_counts, recent_durations, since, jobs))
        };

        match timeout(HEALTH_CHECK_TIMEOUT, probe).await {
            Ok(Ok((latency, heavy, light, counts, durations, recent_counts, recent_durations, since, jobs))) => (
                DependencyHealth::up(latency),
                QueueHealth {
                    heavy: Some(heavy),
                    light: Some(light),
                    completed_heavy: Some(jobs.get("heavy").copied().unwrap_or(0)),
                    completed_light: Some(jobs.get("light").copied().unwrap_or(0)),
                },
                Some(summarize_traffic(counts, durations, recent_counts, recent_durations, since)),
            ),
            Ok(Err(e)) => (DependencyHealth::down(e), Self::unknown_queues(), None),
            Err(_) => (DependencyHealth::down("timed out"), Self::unknown_queues(), None),
        }
    }
}

pub struct MiscApi;


#[OpenApi(tag = "ApiTags::Misc")]
impl MiscApi {
    /// All URLs needed to generate the site's XML sitemaps.
    #[oai(path = "/sitemap-data", method = "get")]
    async fn sitemap_data(&self, data: Data<&AppData>) -> Response<SitemapData> {
        let servers = or_ise!(sqlx::query_as!(DbServerSitemap, "
            SELECT server_id, readable_link
            FROM server",
        ).fetch_all(&*data.pool.clone()).await);
        let players = or_ise!(sqlx::query_as!(DbPlayerSitemap, "
            SELECT server_id, server_readable_link, player_id, recent_online
            FROM (
                SELECT pss.server_id,
                       s.readable_link AS server_readable_link,
                       pss.player_id,
                       MAX(pss.started_at) AS recent_online,
                       ROW_NUMBER() OVER (PARTITION BY pss.server_id ORDER BY MAX(started_at) DESC) AS rn
                FROM player_server_session pss
                JOIN server s ON s.server_id=pss.server_id
                WHERE started_at >= CURRENT_TIMESTAMP - INTERVAL '1 days'
                  AND NOT website.is_player_anonymized(pss.player_id, s.community_id)
                GROUP BY pss.server_id, s.readable_link, pss.player_id
            ) ranked
            WHERE rn <= 20",
        ).fetch_all(&*data.pool.clone()).await);
        let maps = or_ise!(sqlx::query_as!(DbMapSitemap, "
            SELECT s.server_id, s.readable_link AS server_readable_link, map AS map_name, MAX(started_at) last_played
            FROM server_map_played smp
            JOIN server s ON smp.server_id=s.server_id
            GROUP BY smp.map, s.server_id, s.readable_link",
        ).fetch_all(&*data.pool.clone()).await);

        let servers: Vec<SitemapServer> = servers.into_iter().filter_map(|s| {
            Some(SitemapServer {
                server_id: s.server_id?,
                readable_link: s.readable_link,
            })
        }).collect();

        let maps: Vec<SitemapMap> = maps.into_iter().filter_map(|m| {
            Some(SitemapMap {
                server_id: m.server_id?,
                server_readable_link: m.server_readable_link,
                map_name: m.map_name?,
                last_played: m.last_played.map(|d| d.date().to_string()),
            })
        }).collect();

        let players: Vec<SitemapPlayer> = players.into_iter().filter_map(|p| {
            Some(SitemapPlayer {
                server_id: p.server_id?,
                server_readable_link: p.server_readable_link,
                player_id: p.player_id?,
                recent_online: p.recent_online.map(|d| d.date().to_string()),
            })
        }).collect();

        response!(ok SitemapData { servers, maps, players })
    }
    /// Always answers 200, even when a dependency is down.
    #[oai(path = "/health", method = "get")]
    async fn am_i_okie(&self, Data(app): Data<&AppData>) -> Response<IAmOkie>{
        response!(ok app.health_monitor.current().await)
    }
    async fn generate_thumbnail(&self, app: &AppData, thumbnail_type: &ThumbnailType, full_filename: &str) -> Result<Vec<u8>, ThumbnailError> {
        let mut filenames = full_filename.splitn(2, "--");
        let game_type = filenames.next().unwrap_or(GAME_TYPES[0]);
        let filename = filenames.next().unwrap_or(full_filename);
        let image_url = if game_type == WORKSHOP_IMAGE_SOURCE {
            // Only maps the scraper stored a Workshop preview for, so this can't fetch arbitrary URLs.
            let map_name = filename.strip_suffix(".jpg").unwrap_or(filename);
            let url = get_workshop_images(&app.pool, &app.cache).await
                .remove(map_name)
                .ok_or_else(|| ThumbnailError::FetchUrlError(format!("No workshop image for {map_name}")))?;
            // Steam's `?imw=..&imh=..` resize params letterbox and can shrink it; the bare URL is the
            // original upload.
            match url.split_once('?') {
                Some((base, _)) => base.to_string(),
                None => url,
            }
        } else if game_type.starts_with(SCREENSHOT_IMAGE_SOURCE) {
            let map_name = filename.strip_suffix(".jpg").unwrap_or(filename);
            get_screenshot_images(&app.pool, &app.cache).await
                .url_for_source(map_name, game_type)
                .ok_or_else(|| ThumbnailError::FetchUrlError(format!("No screenshot for {map_name}")))?
                .to_string()
        } else {
            format!("{BASE_URL}/{game_type}/{filename}")
        };

        tracing::debug!("Fetching {image_url}");
        let response = http_client()
            .get(&image_url)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|_| ThumbnailError::FetchUrlError(image_url))?;
        let bytes = response.bytes()
            .await
            .map_err(
            |_e| ThumbnailError::FetchUrlError("Couldn't get image response bytes!".to_string())
        )?;
        let img = image::load_from_memory(&bytes)
            .map_err(|e| ThumbnailError::ImageGeneratorError(format!("Error loading image memory: {e}")))?;

        let ratio = img.width() / img.height() ;
        let width = match thumbnail_type {
            ThumbnailType::Small => 180,
            ThumbnailType::Medium => 500,
            ThumbnailType::Large => 1122,
            ThumbnailType::ExtraLarge => img.width(),
        };
        let height = ratio * width;
        let thumbnail = img.resize(width, height, FilterType::Lanczos3);

        let path = get_env_default("CACHE_THUMBNAIL").unwrap_or_default();
        let save_path = PathBuf::from(path).join(thumbnail_type.to_string());
        fs::create_dir_all(&save_path)
            .map_err(|e| ThumbnailError::ImageGeneratorError(format!("Error creating folder: {e}")))
            .await?;
        // The full name, source prefix included, so maps sharing a name across sources don't collide
        // and both the lookup below and nginx's `try_files` find it.
        let save_path= save_path.join(full_filename);
        tracing::debug!("Saving {}", save_path.display());
        let mut buffer = Cursor::new(Vec::new());
        thumbnail.write_to(&mut buffer, image::ImageFormat::Jpeg)
            .map_err(|e| ThumbnailError::ImageGeneratorError(format!("Error writing buffer: {e}")))?;

        fs::write(&save_path, buffer.get_ref()).await
            .map_err(|e| ThumbnailError::ImageGeneratorError(format!("Error writing thumbnail: {e}")))?;

        Ok(buffer.into_inner())
    }
    async fn get_map_thumbnail(&self, app: &AppData, thumbnail_type: &ThumbnailType, filename: &str) -> Result<Vec<u8>, ThumbnailError> {
        let path = get_env_default("CACHE_THUMBNAIL").unwrap_or_default();
        let file_path = PathBuf::from(path).join(thumbnail_type.to_string()).join(filename);

        if file_path.exists() {
            let reading = fs::read(file_path).await
                .map_err(|e| ThumbnailError::ImageGeneratorError(format!("Error writing thumbnail: {e}")))?;
            return Ok(reading);
        }

        self.generate_thumbnail(app, thumbnail_type, &filename).await
    }
    /// Fetch (or generate and cache) a resized map thumbnail. `filename` is `<source>--<map>.jpg`,
    /// where the source is a Vauff game key, `workshop` for the map's Steam Workshop preview or
    /// `shot-<game>-<version>` for our own screenshot.
    #[oai(path = "/thumbnails/:thumbnail_type/:filename", method = "get")]
    async fn get_thumbnail(&self, Data(app): Data<&AppData>, thumbnail_type: Path<ThumbnailType>, filename: Path<String>) -> JpegResponse {
        match self.get_map_thumbnail(app, &thumbnail_type.0, &filename).await {
            Ok(image_data) => JpegResponse::Ok(Binary(image_data)),
            Err(e) => {
                tracing::warn!("{e}");
                JpegResponse::NotFound
            },
        }
    }
    /// Currently-published, non-expired site announcements, newest first.
    #[oai(path="/announcements", method="get")]
    async fn get_annouce(&self, Data(app): Data<&AppData>) -> Response<Vec<Announcement>>{
        let pool = &*app.pool.clone();
        let func = || sqlx::query_as!(DbAnnouncement, "
            SELECT id, type AS \"type: AnnouncementTypeState\", title, text, created_at, published_at, expires_at, show
            FROM website.announce
            WHERE show = true
              AND (expires_at IS NULL OR expires_at > CURRENT_TIMESTAMP)
            ORDER BY created_at DESC
        ").fetch_all(pool);

        let value = or_ise!(cached_response(ANNOUNCEMENTS_CACHE_KEY, &app.cache, HOUR, func).await) ;
        let now = OffsetDateTime::now_utc();
        let live: Vec<DbAnnouncement> = value.result
            .into_iter()
            .filter(|a| a.published_at <= now && a.expires_at.is_none_or(|expires| expires > now))
            .collect();
        response!(ok live.iter_into())
    }
    #[oai(path="/discord/members", method="get")]
    async fn get_discord_members(&self, Data(app): Data<&AppData>) -> Response<DiscordMembers>{
        let pool = &*app.pool.clone();
        let func = || sqlx::query_as!(DbDiscordMembers, "
            SELECT member_count, updated_at
            FROM website.discord_guild_stats
            ORDER BY updated_at DESC
            LIMIT 1
        ").fetch_optional(pool);

        let value = or_ise!(cached_response("discord_members", &app.cache, 5 * 60, func).await);
        match value.result {
            Some(members) => response!(ok members.into()),
            None => response!(err "No Discord member count yet", ErrorCode::NotFound),
        }
    }
    /// Server-sent event stream of live database changes.
    #[oai(path = "/events/data-updates", method = "get")]
    async fn sse_new_rows(&self, Data(app): Data<&AppData>) -> LiveEventResponse {
        let Ok(permit) = app.live_events.clients.clone().try_acquire_owned() else {
            tracing::warn!("Refusing SSE client: {MAX_SSE_CLIENTS} streams already open");
            return LiveEventResponse::TooManyClients;
        };
        let mut receiver = app.live_events.events.subscribe();

        let stream = async_stream::stream! {
            let _permit: OwnedSemaphorePermit = permit;
            let mut heartbeat_interval = interval(Duration::from_secs(10));

            loop {
                tokio::select! {
                    result = receiver.recv() => {
                        match result {
                            Ok(event) => yield event,
                            Err(RecvError::Lagged(missed)) => {
                                tracing::warn!("SSE client lagged behind, skipped {missed} events");
                                continue;
                            },
                            Err(RecvError::Closed) => break,
                        }
                    },
                    _ = heartbeat_interval.tick() => {
                        yield NewRowEvent {
                            channel: "heartbeat".to_string(),
                            payload: "{}".to_string(),
                        };
                    },
                }
            }
        };

        LiveEventResponse::Stream(
            EventStream::new(stream.boxed()),
            "no-cache, no-transform".to_string(),
            "no".to_string(),
        )
    }
    /// Server-sent event stream of who is on a game server right now, read live over A2S, for
    /// auto join. Starts with a `snapshot` of every player name and the slot counts, then sends one
    /// `join`/`leave` per name, `meta` when max players, map or online state changes, and `poll`
    /// each time the server answers. Clients count free slots themselves. One A2S poller runs per
    /// server, only while someone listens.
    ///
    /// `armed=true` lists this stream in the server's auto join waiting list (sent to everyone as
    /// `waiting`) until shortly after it closes: by name with a `ticket` from the ticket route,
    /// else anonymously. Streams from one browser tab share a `tab` id so it is listed once.
    ///
    /// Each stream ends after about two minutes with a `rotate` event, and clients reconnect. A
    /// stream opened with a `conn` id can be ended early through the close route.
    #[oai(path = "/events/servers/:server_id/players", method = "get")]
    async fn server_players_stream(
        &self, Data(app): Data<&AppData>, ServerExtractor(server): ServerExtractor,
        Query(armed): Query<Option<bool>>, Query(ticket): Query<Option<String>>, Query(tab): Query<Option<String>>,
        Query(conn): Query<Option<String>>,
    ) -> SlotEventResponse {
        let (Some(host), Some(port)) = (
            server.server_ip.clone().filter(|ip| !ip.is_empty()),
            server.server_port.and_then(|port| u16::try_from(port).ok()),
        ) else {
            return SlotEventResponse::NoAddress;
        };
        let Ok(permit) = app.slot_watch.clients.clone().try_acquire_owned() else {
            tracing::warn!("Refusing slot stream: {MAX_SLOT_CLIENTS} streams already open");
            return SlotEventResponse::TooManyClients;
        };
        let (watch, mut receiver, snapshot) = app.slot_watch.subscribe(&server.server_id, host, port);
        let waiter = armed.unwrap_or(false).then(|| {
            ticket.as_deref()
                .and_then(|ticket| read_ticket(get_env("NEXTAUTH_SECRET").as_bytes(), ticket, &server.server_id))
                .unwrap_or_default()
        });
        let waiting = waiter.map(|waiter| watch.add_waiter(tab.as_deref(), waiter));
        let open = conn.as_deref()
            .filter(|conn| valid_client_id(conn))
            .map(|conn| app.slot_watch.open_stream(&server.server_id, conn));
        // A proxy in front (Cloudflare) can keep this stream open long after its browser left: it
        // keeps reading, so neither nginx nor this loop ever sees the client go. Ending every stream
        // after a while bounds how long such a ghost holds a client slot, the A2S poller, and a
        // place in the waiting list. Jittered so many tabs do not reconnect in step.
        let lifetime = SLOT_STREAM_LIFETIME + Duration::from_millis(rng().random_range(0..=SLOT_STREAM_JITTER_MS));

        let stream = async_stream::stream! {
            let _permit: OwnedSemaphorePermit = permit;
            let _waiting = waiting;
            let closed = open.as_ref().map(|open| open.closed.clone());
            let _open = open;
            let ends = tokio::time::sleep(lifetime);
            tokio::pin!(ends);
            let mut heartbeat_interval = interval(Duration::from_secs(10));
            heartbeat_interval.reset();
            if let Some(snapshot) = snapshot {
                yield snapshot;
            }

            loop {
                tokio::select! {
                    result = receiver.recv() => {
                        match result {
                            Ok(event) => yield event,
                            Err(RecvError::Lagged(missed)) => {
                                tracing::warn!("Slot stream lagged {missed} events, resending a snapshot");
                                let (fresh, snapshot) = watch.subscribe();
                                receiver = fresh;
                                if let Some(snapshot) = snapshot {
                                    yield snapshot;
                                }
                            },
                            Err(RecvError::Closed) => break,
                        }
                    },
                    _ = heartbeat_interval.tick() => {
                        yield SlotEvent::heartbeat(watch.seq());
                    },
                    _ = &mut ends => {
                        yield SlotEvent::rotate(watch.seq());
                        break;
                    },
                    // The page said it left; nothing on the wire would have told us.
                    _ = async { match &closed { Some(closed) => closed.notified().await, None => std::future::pending().await } } => break,
                }
            }
        };

        SlotEventResponse::Stream(
            EventStream::new(stream.boxed()),
            "no-cache, no-transform".to_string(),
            "no".to_string(),
        )
    }
    /// Ends the player stream this page opened with `conn`. The page sends it (as a beacon) when it
    /// closes a stream or unloads, because a proxy in front may never pass the disconnect on.
    /// Always 204, whether or not such a stream was open.
    #[oai(path = "/events/servers/:server_id/players/close", method = "post")]
    async fn server_players_close(
        &self, Data(app): Data<&AppData>, Path(server_id): Path<String>, Query(conn): Query<String>,
    ) -> SlotCloseResponse {
        if valid_client_id(&conn) {
            app.slot_watch.close(&server_id, &conn);
        }
        SlotCloseResponse::Closed
    }
    /// A ticket that names the signed-in user in this server's auto join waiting list. Pass it to
    /// the player stream as `ticket`; `EventSource` cannot send an `Authorization` header. Users who
    /// anonymized themselves in the server's community get a nameless one and are counted only.
    #[oai(path = "/events/servers/:server_id/players/ticket", method = "post")]
    async fn server_players_ticket(
        // The token first, so a caller without one is turned away before any database lookup.
        &self, TokenBearer(user): TokenBearer, Data(app): Data<&AppData>, ServerExtractor(server): ServerExtractor,
    ) -> Response<SlotTicket> {
        let public = player_public_on_server(app, &user.id.to_string(), &server.server_id).await
            .unwrap_or_else(|e| {
                tracing::warn!("Anonymization check failed, listing the waiter anonymously: {e}");
                false
            });
        let name = Some(user.global_name.trim().to_string()).filter(|name| public && !name.is_empty());
        let ticket = issue_ticket(get_env("NEXTAUTH_SECRET").as_bytes(), user.id, name, &server.server_id);
        response!(ok SlotTicket { ticket })
    }
    /// The newest live events, newest first, so `/live` starts with history before the stream.
    #[oai(path = "/events/history", method = "get")]
    async fn live_event_history(&self, Data(app): Data<&AppData>) -> LiveEventHistoryResponse {
        let raw: Vec<String> = match app.cache.redis_pool.get().await {
            Ok(mut conn) => conn.lrange(LIVE_EVENT_HISTORY_KEY, 0, LIVE_EVENT_HISTORY_SIZE - 1)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!("Failed to read live event history: {e}");
                    Vec::new()
                }),
            Err(e) => {
                tracing::warn!("Failed to reach redis for live event history: {e}");
                Vec::new()
            }
        };
        let events = raw.iter()
            .filter_map(|json| serde_json::from_str::<NewRowEvent>(json).ok())
            .collect();
        let events = drop_anonymized_history(app, events).await;

        LiveEventHistoryResponse::Ok(Json(ResponseObject::ok(events)), "no-store".to_string())
    }
}

#[cfg(test)]
mod live_event_tests {
    use super::*;

    fn event(channel: &str) -> NewRowEvent {
        NewRowEvent { channel: channel.to_string(), payload: "{}".to_string() }
    }

    #[tokio::test]
    async fn one_publisher_reaches_every_subscriber() {
        let hub = LiveEventHub::new();
        let mut first = hub.events.subscribe();
        let mut second = hub.events.subscribe();

        hub.publisher().send(event("map_changed")).expect("subscribers are listening");

        assert_eq!(first.recv().await.unwrap().channel, "map_changed");
        assert_eq!(second.recv().await.unwrap().channel, "map_changed");
    }

    #[tokio::test]
    async fn publishing_with_nobody_connected_is_not_fatal() {
        let hub = LiveEventHub::new();
        assert!(hub.publisher().send(event("player_activity")).is_err());
        let mut receiver = hub.events.subscribe();
        hub.publisher().send(event("player_activity")).expect("subscriber is listening");
        assert_eq!(receiver.recv().await.unwrap().channel, "player_activity");
    }

    #[tokio::test]
    async fn a_lagging_subscriber_is_told_what_it_missed_and_carries_on() {
        let hub = LiveEventHub::new();
        let mut slow = hub.events.subscribe();

        for _ in 0..LIVE_EVENT_BUFFER + 1 {
            let _ = hub.publisher().send(event("player_activity"));
        }

        assert!(matches!(slow.recv().await, Err(RecvError::Lagged(_))));
        assert_eq!(slow.recv().await.unwrap().channel, "player_activity");
    }

    #[tokio::test]
    async fn player_events_fail_closed() {
        let app = crate::workers::test_support::fake_app_data();

        assert!(should_forward_live_event(&app, &event("map_changed")).await);
        assert!(should_forward_live_event(&app, &event("heartbeat")).await);
        let unreadable = NewRowEvent { channel: "player_activity".to_string(), payload: "not json".to_string() };
        assert!(!should_forward_live_event(&app, &unreadable).await, "an unreadable player event names nobody safely");
        let join = NewRowEvent {
            channel: "player_activity".to_string(),
            payload: r#"{"player_id":"1","server_id":"1","event_name":"join"}"#.to_string(),
        };
        assert!(!should_forward_live_event(&app, &join).await, "no answer on anonymization means hidden");
        let infraction = NewRowEvent {
            channel: "infraction_new".to_string(),
            payload: r#"{"payload":{"steam64_id":"76561198000000000"}}"#.to_string(),
        };
        assert!(!should_forward_live_event(&app, &infraction).await, "infractions name a player too");
    }

    #[tokio::test]
    async fn geolocation_activity_never_reaches_the_feed() {
        let app = crate::workers::test_support::fake_app_data();
        let activity = |name: &str| NewRowEvent {
            channel: "player_activity".to_string(),
            payload: format!(r#"{{"player_id":"1","server_id":"1","event_name":"{name}"}}"#),
        };

        assert!(!should_forward_live_event(&app, &activity("geolocate")).await);
        assert!(!should_forward_live_event(&app, &activity("location")).await);
    }

    #[tokio::test]
    async fn history_drops_player_events_it_cannot_clear() {
        let app = crate::workers::test_support::fake_app_data();
        let history = vec![
            event("map_changed"),
            NewRowEvent {
                channel: "infraction_new".to_string(),
                payload: r#"{"payload":{"player":{"gs_id":"76561198000000000"}}}"#.to_string(),
            },
            NewRowEvent {
                channel: "player_activity".to_string(),
                payload: r#"{"player_id":"1","server_id":"unknown","event_name":"join"}"#.to_string(),
            },
        ];

        let kept = drop_anonymized_history(&app, history).await;
        assert_eq!(
            kept.iter().map(|e| e.channel.as_str()).collect::<Vec<_>>(),
            vec!["map_changed"],
            "only events about no player survive when anonymization cannot be checked",
        );
    }

    #[tokio::test]
    async fn a_finished_stream_returns_its_client_slot() {
        let hub = LiveEventHub::new();
        let permits: Vec<_> = (0..MAX_SSE_CLIENTS)
            .map(|_| hub.clients.clone().try_acquire_owned().expect("under the cap"))
            .collect();

        assert!(hub.clients.clone().try_acquire_owned().is_err(), "cap should reject the next client");

        drop(permits);
        assert!(hub.clients.clone().try_acquire_owned().is_ok(), "a closed stream frees its slot");
    }
}

#[cfg(test)]
mod traffic_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn hash(entries: &[(&str, i64)]) -> HashMap<String, i64> {
        entries.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    fn graph_point(bucket: u64, count: Option<i64>, duration: Option<i64>) -> AvgGraphPoint {
        build_avg_graph(
            &[(bucket * AVG_GRAPH_BUCKET_SECS) as i64],
            &[count],
            &[duration],
        ).remove(0)
    }

    fn lifetime_only(
        counts: HashMap<String, i64>,
        durations: HashMap<String, i64>,
        since: Option<i64>,
    ) -> TrafficHealth {
        summarize_traffic(counts, durations, HashMap::new(), HashMap::new(), since)
    }

    #[test]
    fn averages_are_microseconds_per_request_in_milliseconds() {
        let traffic = lifetime_only(
            hash(&[("GET /health", 4), ("GET /servers", 2)]),
            hash(&[("GET /health", 2_000), ("GET /servers", 10_000)]),
            Some(1_700_000_000),
        );

        assert_eq!(traffic.served, 6);
        assert_eq!(traffic.since, Some(1_700_000_000), "the period the total covers rides along");
        assert_eq!(traffic.average_ms, 2.0);
        assert_eq!(traffic.busiest[0].endpoint, "GET /health");
        assert_eq!(traffic.busiest[0].average_ms, 0.5);
        assert_eq!(traffic.busiest[1].average_ms, 5.0);
    }

    #[test]
    fn the_recent_window_wins_over_the_lifetime_figures() {
        let traffic = summarize_traffic(
            hash(&[("GET /health", 1_000_000)]),
            hash(&[("GET /health", 500_000_000)]),
            hash(&[("GET /health", 10)]),
            hash(&[("GET /health", 400_000)]),
            None,
        );

        assert_eq!(traffic.average_ms, 40.0);
        assert_eq!(traffic.busiest[0].average_ms, 40.0);
        assert_eq!(traffic.served, 1_000_000, "the volume figure stays cumulative");
    }

    #[test]
    fn an_endpoint_idle_through_the_window_falls_back_to_its_lifetime_average() {
        let traffic = summarize_traffic(
            hash(&[("GET /health", 100), ("GET /servers", 50)]),
            hash(&[("GET /health", 200_000), ("GET /servers", 500_000)]),
            hash(&[("GET /health", 4)]),
            hash(&[("GET /health", 40_000)]),
            None,
        );

        assert_eq!(traffic.busiest[0].endpoint, "GET /health");
        assert_eq!(traffic.busiest[0].average_ms, 10.0, "seen in the window");
        assert_eq!(traffic.busiest[1].endpoint, "GET /servers");
        assert_eq!(traffic.busiest[1].average_ms, 10.0, "not seen in the window, so 500_000us/50");

        assert_eq!(traffic.average_ms, 10.0);

        let idle = lifetime_only(
            hash(&[("GET /health", 100), ("GET /servers", 50)]),
            hash(&[("GET /health", 200_000), ("GET /servers", 500_000)]),
            None,
        );
        assert!((idle.average_ms - 700_000.0 / 150.0 / 1000.0).abs() < f64::EPSILON);
    }

    #[test]
    fn the_window_does_not_reorder_or_retotal_the_list() {
        let traffic = summarize_traffic(
            hash(&[("GET /busy-lifetime", 900), ("GET /busy-now", 10)]),
            hash(&[("GET /busy-lifetime", 900), ("GET /busy-now", 10)]),
            hash(&[("GET /busy-now", 500), ("GET /busy-lifetime", 1)]),
            hash(&[("GET /busy-now", 500), ("GET /busy-lifetime", 1)]),
            Some(1_700_000_000),
        );

        assert_eq!(traffic.busiest[0].endpoint, "GET /busy-lifetime");
        assert_eq!(traffic.busiest[0].served, 900);
        assert_eq!(traffic.served, 910, "cumulative, not the window's 501");
        assert_eq!(traffic.since, Some(1_700_000_000));
    }

    #[test]
    fn a_half_written_field_does_not_poison_the_averages() {
        let counted_only = lifetime_only(hash(&[("GET /health", 2)]), hash(&[]), None);
        assert_eq!(counted_only.busiest[0].average_ms, 0.0);
        assert_eq!(counted_only.served, 2);

        let timed_only = lifetime_only(hash(&[]), hash(&[("GET /health", 5_000)]), None);
        assert!(timed_only.busiest.is_empty());
        assert_eq!(timed_only.served, 0);
        assert_eq!(timed_only.average_ms, 0.0);

        let recent_timed_only = summarize_traffic(
            hash(&[("GET /health", 4)]),
            hash(&[("GET /health", 8_000)]),
            hash(&[]),
            hash(&[("GET /health", 999_000)]),
            None,
        );
        assert_eq!(recent_timed_only.busiest[0].average_ms, 2.0);
        assert_eq!(recent_timed_only.average_ms, 2.0);

        let recent_zero_count = summarize_traffic(
            hash(&[("GET /health", 4)]),
            hash(&[("GET /health", 8_000)]),
            hash(&[("GET /health", 0)]),
            hash(&[("GET /health", 999_000)]),
            None,
        );
        assert_eq!(recent_zero_count.busiest[0].average_ms, 2.0);
        assert_eq!(recent_zero_count.average_ms, 2.0);
    }

    #[test]
    fn the_list_is_capped_and_ordered_deterministically() {
        let entries: Vec<(String, i64)> = (0..TRAFFIC_TOP_N + 5)
            .map(|i| (format!("GET /route-{i:02}"), 7))
            .collect();
        let counts: HashMap<String, i64> = entries.into_iter().collect();

        let traffic = lifetime_only(counts.clone(), HashMap::new(), None);
        assert_eq!(traffic.busiest.len(), TRAFFIC_TOP_N);
        assert_eq!(traffic.served, 7 * (TRAFFIC_TOP_N as i64 + 5), "the total counts every endpoint, not just the listed ones");

        let names: Vec<&str> = traffic.busiest.iter().map(|e| e.endpoint.as_str()).collect();
        assert_eq!(names[0], "GET /route-00");
        assert_eq!(
            names,
            lifetime_only(counts, HashMap::new(), None).busiest.iter()
                .map(|e| e.endpoint.as_str()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn bucket_keys_are_the_cumulative_keys_suffixed_with_the_minute() {
        let (counts, durations) = metrics_bucket_keys(28_333_333);
        assert_eq!(counts, format!("{METRICS_COUNT_KEY}:28333333"));
        assert_eq!(durations, format!("{METRICS_DURATION_KEY}:28333333"));
        assert_ne!(metrics_bucket_keys(28_333_334).0, counts);
    }

    #[test]
    fn the_graph_is_864_points_oldest_first_with_nulls_for_silence() {
        let mut counts = vec![None; AVG_GRAPH_BUCKETS as usize];
        let mut durations = vec![None; AVG_GRAPH_BUCKETS as usize];

        counts[0] = Some(2);
        durations[0] = Some(3_000);
        let last = AVG_GRAPH_BUCKETS as usize - 1;
        counts[last] = Some(1);

        let timestamps: Vec<i64> = (0..AVG_GRAPH_BUCKETS as i64)
            .map(|i| i * AVG_GRAPH_BUCKET_SECS as i64)
            .collect();
        let graph = build_avg_graph(&timestamps, &counts, &durations);
        assert_eq!(graph.len(), AVG_GRAPH_BUCKETS as usize);
        assert_eq!(graph[0].timestamp, 0);
        assert_eq!(graph[0].value, Some(1.5));
        assert_eq!(graph[1].value, None);
        assert_eq!(graph[last].value, Some(0.0));

        assert_eq!(graph[0].count, Some(2));
        assert_eq!(graph[1].count, None, "a silent bucket is unknown traffic, not zero traffic");
        assert_eq!(graph[last].count, Some(1));
    }

    #[test]
    fn overall_metric_keys_are_prefixed_and_distinct_per_bucket() {
        let (counts, durations) = overall_metric_keys(28_333_333);
        assert_eq!(counts, format!("{METRICS_OVERALL_COUNT_PREFIX}28333333"));
        assert_eq!(durations, format!("{METRICS_OVERALL_DURATION_PREFIX}28333333"));
        assert_ne!(overall_metric_keys(28_333_334).0, counts);
    }

    #[test]
    fn same_bucket_refresh_replaces_only_the_current_point() {
        let mut graph = vec![
            graph_point(100, Some(2), Some(2_000)),
            graph_point(101, Some(1), Some(1_000)),
        ];
        let first = graph[0].clone();

        assert!(merge_graph_refresh(
            &mut graph,
            vec![graph_point(101, Some(4), Some(12_000))],
        ));
        assert_eq!(graph.len(), 2);
        assert_eq!(graph[0], first);
        assert_eq!(graph[1].count, Some(4));
        assert_eq!(graph[1].value, Some(3.0));
    }

    #[test]
    fn rollover_finalizes_appends_and_keeps_exactly_three_days() {
        let first_bucket = 1_000;
        let mut graph: Vec<_> = (first_bucket..first_bucket + AVG_GRAPH_BUCKETS)
            .map(|bucket| graph_point(bucket, Some(1), Some(1_000)))
            .collect();
        let closed_bucket = first_bucket + AVG_GRAPH_BUCKETS - 1;

        assert!(merge_graph_refresh(
            &mut graph,
            vec![
                graph_point(closed_bucket, Some(5), Some(10_000)),
                graph_point(closed_bucket + 1, None, None),
            ],
        ));
        assert_eq!(graph.len(), AVG_GRAPH_BUCKETS as usize);
        assert_eq!(graph[0].timestamp, ((first_bucket + 1) * AVG_GRAPH_BUCKET_SECS) as i64);
        assert_eq!(graph[graph.len() - 2].count, Some(5));
        assert_eq!(graph.last().unwrap().count, None);
    }

    #[test]
    fn missed_buckets_are_appended_as_ordered_gaps() {
        let mut graph = vec![graph_point(200, Some(1), Some(1_000))];
        assert!(merge_graph_refresh(
            &mut graph,
            vec![
                graph_point(200, Some(2), Some(4_000)),
                graph_point(201, None, None),
                graph_point(202, Some(3), Some(9_000)),
            ],
        ));

        assert_eq!(graph.iter().map(|point| point.timestamp).collect::<Vec<_>>(), vec![
            (200 * AVG_GRAPH_BUCKET_SECS) as i64,
            (201 * AVG_GRAPH_BUCKET_SECS) as i64,
            (202 * AVG_GRAPH_BUCKET_SECS) as i64,
        ]);
        assert_eq!(graph[1].value, None);
        assert_eq!(graph[2].value, Some(3.0));
    }

    #[test]
    fn discontinuous_refresh_is_rejected_without_mutating_the_graph() {
        let mut graph = vec![graph_point(300, Some(1), Some(1_000))];
        let original = graph.clone();
        assert!(!merge_graph_refresh(
            &mut graph,
            vec![
                graph_point(300, Some(2), Some(2_000)),
                graph_point(302, Some(1), Some(1_000)),
            ],
        ));
        assert_eq!(graph, original);
    }

    #[test]
    fn graph_refresh_selection_handles_empty_backward_and_large_gaps() {
        assert_eq!(graph_refresh_buckets(Some(50), 50), Some(vec![50]));
        assert_eq!(graph_refresh_buckets(Some(50), 52), Some(vec![50, 51, 52]));
        assert_eq!(graph_refresh_buckets(None, 50), None, "an empty cache needs a full load");
        assert_eq!(graph_refresh_buckets(Some(51), 50), None, "a backward clock needs a full load");
        assert_eq!(
            graph_refresh_buckets(Some(50), 50 + AVG_GRAPH_BUCKETS),
            None,
            "a gap as large as the window is cheaper and safer to reload",
        );
    }

    #[tokio::test]
    async fn failed_incremental_fetch_retains_the_last_successful_graph() {
        let monitor = HealthMonitor::unavailable();
        let bucket = current_avg_graph_bucket();
        let original = vec![graph_point(bucket, Some(2), Some(4_000))];
        monitor.snapshot.write().await.avg_graph = Some(original.clone());

        let cache = crate::workers::test_support::fake_cache();
        monitor.refresh_graph(&cache).await;

        assert_eq!(monitor.snapshot.read().await.avg_graph.as_ref(), Some(&original));
    }

    #[tokio::test(start_paused = true)]
    async fn periodic_refresh_waits_for_a_full_interval_after_warmup() {
        let calls = Arc::new(AtomicUsize::new(0));
        let task_calls = calls.clone();
        let task = tokio::spawn(run_periodically(HEALTH_REFRESH_INTERVAL, move || {
            let calls = task_calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
            }
        }));

        tokio::task::yield_now().await;
        assert_eq!(calls.load(Ordering::SeqCst), 0, "the prewarmed monitor must not refresh immediately");
        tokio::time::advance(HEALTH_REFRESH_INTERVAL - Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(GRAPH_REFRESH_INTERVAL, Duration::from_secs(60));

        task.abort();
    }
}
