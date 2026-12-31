use poem::middleware::Cors;
use poem::{listener::TcpListener, EndpointExt, Route, Server};
use poem_openapi::{ContactObject, OpenApiService};
mod routers;
mod global_serializer;
mod core;
mod workers;
mod models;
mod api_models;
mod mcp;

use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Pool, Postgres};
use core::utils::get_env_default;
use crate::routers::graphs::{CountChunkCache, GraphApi};
use crate::routers::players::PlayerApi;
use core::utils::get_env;
use std::env;
use std::sync::Arc;
use std::time::Duration;
use deadpool_redis::{
    Config,
    Hook,
    HookError,
    Runtime,
};
use poem::session::{CookieConfig};
use poem::session::CookieSession;
use dotenv::dotenv;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};
use crate::routers::maps::MapApi;
use crate::routers::global_maps::GlobalMapApi;
use crate::routers::misc::{HealthMonitor, LiveEventHub, MiscApi};
use crate::routers::radars::RadarApi;
use core::updater::*;
use moka::future::Cache;
use crate::api_models::common::{endpoint_metrics, EndpointMetrics, PatternLogger};
use crate::api_models::uri_pattern::PatternTable;
use crate::core::utils::*;
use crate::workers::*;
use crate::workers::consumer;
use crate::core::push_service::*;
use crate::core::slot_watch::SlotWatchHub;
use crate::core::storage::{CharacterStorage, CommunityStorage, AnnouncementStorage, StorageBackend};
use crate::routers::accounts::AccountsApi;
use crate::routers::characters::CharacterApi;
use crate::routers::servers::ServerApi;
use crate::routers::special_thanks::SpecialThanksApi;
use crate::routers::ze_community_links::ZeCommunityLinksApi;
use crate::routers::admin_maps::AdminMapsApi;
use crate::routers::admin_audit::AdminAuditApi;
use crate::routers::admin_servers::AdminServersApi;
use crate::routers::views::ViewsApi;
use crate::routers::recaps::RecapApi;
use crate::mcp::McpEndpoint;

#[derive(Clone)]
struct AppData{
    pool: Arc<Pool<Postgres>>,
    steam_provider: Option<String>,
    cache: Arc<FastCache>,
    player_worker: Arc<PlayerWorker>,
    map_worker: Arc<MapWorker>,
    push_service: Arc<PushNotificationService>,
    character_storage: Arc<CharacterStorage>,
    community_storage: Arc<CommunityStorage>,
    announcement_storage: Arc<AnnouncementStorage>,
    count_chunk_cache: Arc<CountChunkCache>,
    live_events: Arc<LiveEventHub>,
    health_monitor: Arc<HealthMonitor>,
    slot_watch: Arc<SlotWatchHub>,
}
#[derive(Clone)]
struct FastCache{
    redis_pool: deadpool_redis::Pool,
    memory: Arc<Cache<String, String>>
}


fn make_redis_pool() -> deadpool_redis::Pool {
    let cfg = Config::from_url(get_env("REDIS_URL"));
    cfg.create_pool(Some(Runtime::Tokio1))
        .expect("Failed to create pool")
}

fn make_blocking_redis_pool() -> deadpool_redis::Pool {
    let cfg = Config::from_url(get_env("REDIS_URL"));
    cfg.builder()
        .expect("Failed to build pool")
        .post_create(Hook::sync_fn(|conn, _| {
            conn.set_response_timeout(consumer::BLOCKING_RESPONSE_TIMEOUT);
            Ok::<(), HookError>(())
        }))
        .runtime(Runtime::Tokio1)
        .build()
        .expect("Failed to create pool")
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Api,
    Worker,
    All,
}

impl Role {
    fn from_env() -> Self {
        match get_env_default("ROLE").unwrap_or_default().to_uppercase().as_str() {
            "API" => Role::Api,
            "WORKER" => Role::Worker,
            "" | "ALL" => Role::All,
            other => panic!("Unknown ROLE '{other}', expected one of: api, worker, all"),
        }
    }

    fn serves_api(&self) -> bool {
        matches!(self, Role::Api | Role::All)
    }

    fn runs_workers(&self) -> bool {
        matches!(self, Role::Worker | Role::All)
    }
}

const DEFAULT_PORT: &str = "3000";

fn build_api_service() -> OpenApiService<impl poem_openapi::OpenApi, ()> {
    let apis = (
        ServerApi,
        PlayerApi,
        GraphApi,
        MapApi,
        GlobalMapApi,
        RadarApi,
        MiscApi,
        AccountsApi,
        CharacterApi,
        SpecialThanksApi,
        ZeCommunityLinksApi,
        AdminMapsApi,
        AdminAuditApi,
        AdminServersApi,
        ViewsApi,
        RecapApi,
    );
    OpenApiService::new(apis, "ZE Graph API", "1.0.2")
        .description(
            "Read-only API behind zegraph.xyz, tracking CS Zombie Escape servers across the \
            western community (GFL and others) plus player playtime, map statistics and \
            geographic distribution. Player data comes from a separate, unpublished scraper; \
            this API only ever reads what the scraper already wrote. Endpoints under Admin* \
            require an authenticated user holding the corresponding role.",
        )
        .contact(ContactObject::new().url("https://github.com/InterStella0/zegraph-web"))
        .server("https://zegraph.xyz/data/api")
}

const NON_SPEC_PATTERNS: &[&str] = &["/mcp"];

fn build_app(data: AppData, environment: &str, swagger_ui_enabled: bool) -> impl poem::Endpoint + use<> {
    let api_service = build_api_service();

    let mut route = Route::new();
    if swagger_ui_enabled || environment.to_uppercase() == "DEVELOPMENT" {
        let html = api_service.swagger_ui_html()
            .replacen("<title>Swagger UI</title>", "<title>ZE Graph API — Swagger UI</title>", 1);
        let ui = poem::endpoint::make_sync(move |_| poem::web::Html(html.clone()));
        route = route.nest("/ui", ui);
    }
    let mcp_service = build_api_service();
    let mcp_spec = mcp_service.spec();
    let mcp_api = Route::new().nest("/", mcp_service).data(data.clone());
    route = route.at("/mcp", McpEndpoint::new(mcp_api, &mcp_spec, data.clone()));
    route.nest("/", api_service)
        .with(Cors::new())
        .with(PatternLogger::new(PatternTable::from_spec(&mcp_spec, NON_SPEC_PATTERNS)))
        .with(CookieSession::new(CookieConfig::default()))
        .data(data)
}

async fn run_main() {
    let environment = get_env_default("ENVIRONMENT").unwrap_or(String::from("DEVELOPMENT"));
    let pre_calculate = get_env_bool("PRECALCULATE", false);
    let role = Role::from_env();
    let tracing_filter = EnvFilter::default()
        .add_directive(LevelFilter::INFO.into());

    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer())
        .with(tracing_filter)
        .init();
    tracing::info!("ENVIRONMENT: {environment}");
    tracing::info!("ROLE: {}", match role {
        Role::Api => "api (http only)",
        Role::Worker => "worker (background only)",
        Role::All => "all (http + background)",
    });
    let pg_conn = get_env("DATABASE_URL");
    const POOL_SIZE: u32 = 20;
    let job_concurrency = role.runs_workers().then(|| {
        let concurrency = consumer::JobConcurrency::from_env();
        concurrency.assert_fits_pool(POOL_SIZE);
        tracing::info!(
            "Worker concurrency: heavy={}, light={}",
            concurrency.heavy,
            concurrency.light,
        );
        concurrency
    });
    let pool = PgPoolOptions::new()
        .max_connections(POOL_SIZE)
        .min_connections(5)
        .acquire_timeout(Duration::from_secs(30))
        .idle_timeout(Duration::from_secs(300))
        .connect(&pg_conn).await
        .expect("Couldn't load postgresql connection!");

    let memory = Arc::new(Cache::builder()
        .time_to_live(Duration::from_secs(60))
        .max_capacity(10_000)
        .build());

    let redis_pool = make_redis_pool();
    let cache = Arc::new(FastCache { redis_pool, memory });
    let pool = Arc::new(pool);
    let player_worker = Arc::new(PlayerWorker::new(cache.clone(), pool.clone()));
    let map_worker = Arc::new(MapWorker::new(cache.clone(), pool.clone()));

    let push_service = Arc::new(
        PushNotificationService::new(pool.clone())
            .await
            .expect("Failed to initialize push notification service")
    );

    let worker_pool = pool.clone();
    let worker_cache = cache.clone();
    let metrics_cache = cache.clone();
    let worker_push_service = push_service.clone();

    let storage_backend = StorageBackend::from_env()
        .await
        .expect("Failed to initialize storage backend");

    let character_storage = Arc::new(CharacterStorage::new(storage_backend.clone()));

    let community_storage = Arc::new(CommunityStorage::new(storage_backend.clone()));

    let announcement_storage = Arc::new(AnnouncementStorage::new(storage_backend));
    let media_cleanup_pool = pool.clone();
    let media_cleanup_storage = announcement_storage.clone();

    let live_events = Arc::new(LiveEventHub::new());

    let count_chunk_cache = Arc::new(Cache::builder()
        .time_to_live(Duration::from_secs(2 * DAY))
        .max_capacity(8192)
        .build());

    let health_monitor = if role.serves_api() {
        HealthMonitor::initialize(pool.clone(), cache.clone()).await
    } else {
        HealthMonitor::unavailable()
    };

    let data = AppData {
        pool: pool.clone(),
        steam_provider: Some("http://pfp-provider:3000/api".to_string()),
        cache: cache.clone(),
        player_worker,
        map_worker,
        push_service,
        character_storage,
        community_storage,
        announcement_storage,
        count_chunk_cache,
        live_events: live_events.clone(),
        health_monitor: health_monitor.clone(),
        slot_watch: Arc::new(SlotWatchHub::new()),
    };

    let listener_data = data.clone();
    let port = DEFAULT_PORT;
    let swagger_ui_enabled = get_env_bool("ENABLE_SWAGGER_UI", false);
    let app = build_app(data, &environment, swagger_ui_enabled);

    if role.runs_workers() {
        consumer::spawn_consumers(
            worker_pool.clone(),
            worker_cache.clone(),
            make_blocking_redis_pool(),
            job_concurrency.expect("worker role must configure its consumers"),
        );

        init_map_change_listener(worker_pool.clone(), worker_push_service.clone()).await;

        if pre_calculate {
            init_precalculate(port).await;
        }

        if environment.to_uppercase() == "PRODUCTION" {
            tokio::spawn(async move {
                listen_new_update(&pg_conn, port).await;
            });
        }
    }

    if role.serves_api() {
        health_monitor.spawn(pool, cache);
        init_live_events_listener(live_events, listener_data);
    }

    if !role.serves_api() {
        return run_worker_health_server().await;
    }

    EndpointMetrics::spawn_flusher(endpoint_metrics(), metrics_cache);

    let store_upload_clone = get_env_default("STORE_UPLOAD")
        .unwrap_or_else(|| "./maps".to_string());
    tokio::spawn(async move {
        cleanup_stale_uploads(store_upload_clone).await;
    });
    tokio::spawn(async move {
        cleanup_unreferenced_announcement_media(media_cleanup_pool, media_cleanup_storage).await;
    });

    Server::new(TcpListener::bind(format!("0.0.0.0:{port}")))
        .run(app)
        .await
        .expect("Couldn't run the server!");
}

const WORKER_HEALTH_PORT: &str = "3001";

async fn run_worker_health_server() {
    let route = Route::new().at("/health", poem::endpoint::make_sync(|_| "OK"));
    tracing::info!("Worker health endpoint on 0.0.0.0:{WORKER_HEALTH_PORT}/health");
    Server::new(TcpListener::bind(format!("0.0.0.0:{WORKER_HEALTH_PORT}")))
        .run(route)
        .await
        .expect("Couldn't run the worker health server!");
}

fn init_live_events_listener(hub: Arc<LiveEventHub>, app: AppData) {
    let pg_conn = get_env("DATABASE_URL");
    let events = hub.publisher();
    tokio::spawn(async move {
        live_events_listener(&pg_conn, app, events).await;
    });
}

async fn init_map_change_listener(pool: Arc<PgPool>, push_service: Arc<PushNotificationService>) {
    let pg_conn = get_env("DATABASE_URL");
    tokio::spawn(async move {
        listen_map_change_notifications(&pg_conn, pool, push_service).await;
    });
}


async fn init_precalculate(port: &str){
    let port = String::from(port);
    let pg_conn = get_env("DATABASE_URL");
    let pre_calculate_player = get_env_bool("PRECALCULATE_PLAYER", false);
    let pre_calculate_player_full = get_env_bool("PRECALCULATE_PLAYER_FULL", false);
    let pre_calculate_map = get_env_bool("PRECALCULATE_MAP", false);
    let redis_pool = make_redis_pool();
    let memory = Arc::new(Cache::builder()
        .time_to_live(Duration::from_secs(60))
        .max_capacity(10_000)
        .build());
    let fast = FastCache { redis_pool, memory };
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&pg_conn).await
        .expect("Couldn't load postgresql connection!");
    let arc_pool = Arc::new(pool);
    if pre_calculate_map {
        let port1 = port.clone();
        let pool1 = arc_pool.clone();
        let redis1 = fast.clone();
        tokio::spawn(async move {
            maps_updater(pool1, &port1, redis1).await;
        });
    }
    if pre_calculate_player || pre_calculate_player_full {
        let port1 = port.clone();
        let pool2 = arc_pool.clone();
        let redis2 = fast.clone();
        tokio::spawn(async move {
            recent_players_updater(pool2, &port1, redis2, pre_calculate_player_full).await;
        });
    }
}
#[cfg(test)]
mod route_tests {
    use super::*;
    use crate::api_models::common::{Claims, MAX_KEY_LIST};
    use crate::api_models::uri_pattern::RoutePattern;
    use crate::workers::test_support::fake_app_data;
    use poem::test::TestClient;
    use std::collections::BTreeSet;
    use std::sync::Once;

    const TEST_SECRET: &str = "route-tests-secret";
    const TEST_VIEW_SECRET: &str = "route-tests-view-secret";

    fn init_env() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| unsafe {
            env::set_var("NEXTAUTH_SECRET", TEST_SECRET);
            env::set_var("VIEW_COUNTER_SECRET", TEST_VIEW_SECRET);
        });
    }

    fn client() -> TestClient<impl poem::Endpoint> {
        init_env();
        TestClient::new(build_app(fake_app_data(), "PRODUCTION", false))
    }

    fn spec_paths() -> BTreeSet<String> {
        let spec: serde_json::Value = serde_json::from_str(&build_api_service().spec())
            .expect("spec should be valid JSON");
        spec["paths"]
            .as_object()
            .expect("spec should have a paths object")
            .keys()
            .cloned()
            .collect()
    }

    fn mint_token() -> String {
        init_env();
        let claims = Claims {
            sub: "76561198000000001".to_string(),
            name: "route-test-user".to_string(),
            exp: (chrono::Utc::now().timestamp() + 3600) as usize,
            iss: "ze-graph".to_string(),
        };
        jsonwebtoken::encode(
            &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
            &claims,
            &jsonwebtoken::EncodingKey::from_secret(TEST_SECRET.as_ref()),
        )
        .expect("minting a test token should not fail")
    }

    const PROTECTED: &[(&str, &str)] = &[
        // Names the caller in an auto join waiting list, so it must never mint for a stranger.
        ("POST", "/events/servers/1/players/ticket"),
        ("GET", "/accounts/me"),
        ("GET", "/accounts/me/communities"),
        ("POST", "/accounts/create"),
        ("POST", "/accounts/server-requests"),
        ("POST", "/accounts/me/merge"),
        ("GET", "/accounts/me/anonymize/global"),
        ("POST", "/accounts/me/anonymize/global"),
        ("GET", "/accounts/76561198000000001/anonymize"),
        ("GET", "/accounts/76561198000000001/anonymize/global"),
        ("POST", "/accounts/76561198000000001/anonymize/global"),
        ("GET", "/accounts/me/push/subscriptions"),
        ("GET", "/admin/audit-logs"),
        ("POST", "/admin/announcements/media"),
        ("PUT", "/admin/announcements/00000000-0000-0000-0000-000000000000"),
        ("PUT", "/admin/servers-list/1/address"),
        // Login-only to deter scraping: auth is checked before the server/player lookup.
        ("GET", "/servers/1/players/76561198000000001/hours_of_day"),
        ("GET", "/servers/1/players/76561198000000001/online_heatmap"),
        ("GET", "/servers/1/players/76561198000000001/might_friends"),
        ("POST", "/servers/1/players/76561198000000001/might_friends/calculate"),
        ("GET", "/servers/1/players/76561198000000001/sessions/00000000-0000-0000-0000-000000000000/might_friends"),
        ("GET", "/servers/1/players/76561198000000001/map_pull"),
        ("GET", "/servers/1/sessions/1/all-match"),
        ("GET", "/servers/1/sessions/1/match"),
        ("GET", "/players/76561198000000001/online-activity"),
    ];

    async fn send(cli: &TestClient<impl poem::Endpoint>, method: &str, path: &str, token: Option<&str>) -> poem::http::StatusCode {
        let builder = match method {
            "GET" => cli.get(path),
            "POST" => cli.post(path),
            "PUT" => cli.put(path),
            "DELETE" => cli.delete(path),
            other => panic!("unhandled method {other}"),
        };
        let builder = match token {
            Some(t) => builder.header("Authorization", format!("Bearer {t}")),
            None => builder,
        };
        builder.send().await.0.status()
    }

    /// Guards the `poem-openapi = "=5.1.8"` pin in Cargo.toml, which exists because 5.1.9+
    /// registers path parameters positionally (`:param0`). Every custom `FromRequest` extractor
    /// here reads them by name via `raw_path_param`, so under a newer version they all get `None`.
    #[tokio::test]
    async fn path_param_extractors_receive_named_params() {
        let cli = client();
        for path in [
            "/servers/1/maps/autocomplete",
            "/servers/1/maps/ze_test_map_v1/info",
            "/graph/1/get_regions",
            "/events/servers/1/players",
        ] {
            let status = send(&cli, "GET", path, None).await;
            assert_ne!(
                status,
                poem::http::StatusCode::BAD_REQUEST,
                "GET {path} returned 400, which means the path-param extractor got None rather \
                 than a value. That is the poem-openapi positional-parameter regression — check \
                 whether the `=5.1.8` pin in Cargo.toml was relaxed."
            );
            assert_eq!(
                status,
                poem::http::StatusCode::NOT_FOUND,
                "GET {path} should reach the database lookup and 404 against the dead test pool"
            );
        }
    }

    #[tokio::test]
    async fn player_routes_validate_period_before_the_database() {
        let cli = client();
        for route in [
            "detail", "most_played_maps", "graph/sessions", "regions",
        ] {
            let base = format!("/servers/1/players/76561198000000001/{route}");
            for bad in [
                "2025-13", "2025-6x", "abcd", "2023", "2999-01", "2025-06-15", "2025-06-10..2025-06-01",
                "2025-02-29..2025-03-01", "2999-01-01..2999-01-02",
            ] {
                assert_eq!(
                    send(&cli, "GET", &format!("{base}?period={bad}"), None).await,
                    poem::http::StatusCode::BAD_REQUEST,
                    "GET {base}?period={bad} should fail validation",
                );
            }
            for good in ["2025", "2025-06", "2025-06-01..2025-06-15", "all"] {
                assert_eq!(
                    send(&cli, "GET", &format!("{base}?period={good}"), None).await,
                    poem::http::StatusCode::NOT_FOUND,
                    "GET {base}?period={good} should pass validation and reach the player lookup",
                );
            }
        }
    }

    #[tokio::test]
    async fn map_routes_validate_period_before_the_database() {
        let cli = client();
        for route in [
            "analyze", "regions", "heat-regions", "sessions_distribution", "player_types", "top_players",
            "sessions?page=0",
        ] {
            let base = format!("/servers/1/maps/ze_test_map_v1/{route}");
            let join = if route.contains('?') { '&' } else { '?' };
            for bad in [
                "2025-13", "2025-6x", "abcd", "2023", "2999-01", "2025-06-15", "2025-06-10..2025-06-01",
                "2025-02-29..2025-03-01", "2999-01-01..2999-01-02",
            ] {
                assert_eq!(
                    send(&cli, "GET", &format!("{base}{join}period={bad}"), None).await,
                    poem::http::StatusCode::BAD_REQUEST,
                    "GET {base}{join}period={bad} should fail validation",
                );
            }
            for good in ["2025", "2025-06", "2025-06-01..2025-06-15", "all"] {
                assert_eq!(
                    send(&cli, "GET", &format!("{base}{join}period={good}"), None).await,
                    poem::http::StatusCode::NOT_FOUND,
                    "GET {base}{join}period={good} should pass validation and reach the map lookup",
                );
            }
        }
        assert_eq!(
            send(&cli, "GET", "/servers/1/maps/ze_test_map_v1/periods", None).await,
            poem::http::StatusCode::NOT_FOUND,
        );
    }

    #[tokio::test]
    async fn global_map_routes_404_unknown_maps() {
        let cli = client();
        for route in [
            "info", "analyze", "heat-servers", "sessions?page=0", "top_players", "sessions_distribution",
            "player_types", "musics",
        ] {
            let path = format!("/maps/ze_test_map_v1/{route}");
            assert_eq!(
                send(&cli, "GET", &path, None).await,
                poem::http::StatusCode::NOT_FOUND,
                "GET {path} should reach the map lookup and 404",
            );
        }
    }

    #[tokio::test]
    async fn bulk_routes_validate_key_list() {
        let cli = client();
        let too_many = (0..=MAX_KEY_LIST).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
        for (path, param) in [("/servers/1/maps/images", "maps"), ("/players/pfps", "ids")] {
            assert_eq!(
                send(&cli, "GET", path, None).await,
                poem::http::StatusCode::BAD_REQUEST,
                "GET {path} without {param} should fail validation",
            );
            for bad in ["", ",", "%20,%20", too_many.as_str()] {
                assert_eq!(
                    send(&cli, "GET", &format!("{path}?{param}={bad}"), None).await,
                    poem::http::StatusCode::BAD_REQUEST,
                    "GET {path}?{param}={bad} should fail validation",
                );
            }
        }
        let max = (1..=MAX_KEY_LIST).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
        assert_eq!(
            send(&cli, "GET", &format!("/servers/1/maps/images?maps={max}"), None).await,
            poem::http::StatusCode::NOT_FOUND,
        );
        assert_eq!(
            send(&cli, "GET", &format!("/players/pfps?ids={max}"), None).await,
            poem::http::StatusCode::OK,
        );
    }

    #[test]
    fn spec_exposes_expected_routes() {
        let paths = spec_paths();
        for expected in [
            "/servers/{server_id}/maps/{map_name}/info",
            "/maps/{map_name}/info",
            "/maps/{map_name}/heat-servers",
            "/graph/{server_id}/unique_players/players/{player_id}/sessions/{session_id}",
            "/players/{player_id}/profile",
            "/players/{player_id}/sessions",
            "/communities/{community_id}/unique_players",
            "/communities/{community_id}/concurrent_players",
        ] {
            assert!(paths.contains(expected), "expected {expected} in the spec, got {paths:#?}");
        }
    }

    #[test]
    fn pattern_table_resolves_real_routes() {
        let table = PatternTable::from_spec(&build_api_service().spec(), NON_SPEC_PATTERNS);

        for (path, expected) in [
            ("/servers/1/maps/autocomplete", "/servers/{server_id}/maps/autocomplete"),
            ("/servers/1/maps/ze_test_map_v1/info", "/servers/{server_id}/maps/{map_name}/info"),
            ("/maps/autocomplete", "/maps/autocomplete"),
            ("/maps/ze_test_map_v1/info", "/maps/{map_name}/info"),
            ("/maps/ze_test_map_v1/top_players", "/maps/{map_name}/top_players"),
            ("/graph/1/get_regions", "/graph/{server_id}/get_regions"),
            ("/servers/1/maps/images", "/servers/{server_id}/maps/images"),
            ("/servers/1/maps/ze_test_map_v1/images", "/servers/{server_id}/maps/{map_name}/images"),
            ("/players/pfps", "/players/pfps"),
            ("/players/76561198000000001/pfp", "/players/{player_id}/pfp"),
            ("/mcp", "/mcp"),
        ] {
            assert_eq!(
                table.find(path).map(RoutePattern::uri),
                Some(expected),
                "{path} should resolve to the most specific registered pattern"
            );
        }

        for path in ["/servers/1/maps/a/b/c/d/e/f/g/h", "/not/a/route", "/"] {
            assert!(
                table.find(path).is_none(),
                "{path} matches no route and must resolve to None rather than panic"
            );
        }
    }

    /// The page's leave beacon must work with no login and no database, and say nothing about
    /// whether the stream existed.
    #[tokio::test]
    async fn slot_stream_close_beacon_always_answers_204() {
        let cli = client();
        for path in [
            "/events/servers/1/players/close?conn=0f6c2a1e-1111-2222",
            "/events/servers/1/players/close?conn=bad",
        ] {
            assert_eq!(send(&cli, "POST", path, None).await, poem::http::StatusCode::NO_CONTENT, "{path}");
        }
    }

    const MISSING_TOKEN: poem::http::StatusCode = poem::http::StatusCode::UNAUTHORIZED;
    const INVALID_TOKEN: poem::http::StatusCode = poem::http::StatusCode::FORBIDDEN;

    #[tokio::test]
    async fn protected_routes_reject_bad_tokens() {
        let cli = client();
        let claims = Claims {
            sub: "76561198000000001".to_string(),
            name: "impostor".to_string(),
            exp: (chrono::Utc::now().timestamp() + 3600) as usize,
            iss: "ze-graph".to_string(),
        };
        let forged = jsonwebtoken::encode(
            &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
            &claims,
            &jsonwebtoken::EncodingKey::from_secret(b"a-different-secret"),
        )
        .expect("minting should not fail");

        for (token, expected, case) in [
            (None, MISSING_TOKEN, "an unauthenticated request"),
            (Some("not-a-real-jwt"), INVALID_TOKEN, "a malformed token"),
            (Some(forged.as_str()), INVALID_TOKEN, "a token signed with the wrong secret"),
        ] {
            for (method, path) in PROTECTED {
                let status = send(&cli, method, path, token).await;
                assert_eq!(status, expected, "{method} {path} should reject {case}");
            }
        }
    }

    const PROTECTED_DB_BACKED: &[(&str, &str)] = &[
        ("GET", "/accounts/me"),
        ("GET", "/accounts/me/communities"),
        ("GET", "/accounts/me/push/subscriptions"),
        ("GET", "/admin/communities"),
        ("GET", "/admin/audit-logs"),
        ("GET", "/servers/1/players/76561198000000001/hours_of_day"),
        ("GET", "/servers/1/players/76561198000000001/online_heatmap"),
        ("GET", "/servers/1/players/76561198000000001/might_friends"),
        ("GET", "/servers/1/players/76561198000000001/map_pull"),
        ("GET", "/servers/1/sessions/1/all-match"),
        ("GET", "/servers/1/sessions/1/match"),
        ("GET", "/players/76561198000000001/online-activity"),
    ];

    /// Logged-out visitors can page through a player's newest 90 sessions only. The global listing
    /// decides this before its database lookup, so the dead pool shows where the cut-off falls.
    #[tokio::test]
    async fn anonymous_session_history_stops_at_90_rows() {
        let cli = client();
        let body = |page: usize| {
            let cli = &cli;
            async move {
                let resp = cli.get(format!("/players/76561198000000001/sessions?page={page}")).send().await;
                resp.0.into_body().into_string().await.unwrap()
            }
        };
        assert!(body(9).await.contains("\"code\":403"), "page 9 (rows 90-99) needs a login");
        assert!(!body(8).await.contains("\"code\":403"), "page 8 (rows 80-89) is public");
    }

    #[tokio::test]
    async fn valid_token_passes_the_auth_layer() {
        let cli = client();
        let token = mint_token();
        for (method, path) in PROTECTED_DB_BACKED {
            let status = send(&cli, method, path, Some(&token)).await;
            assert!(
                status != MISSING_TOKEN && status != INVALID_TOKEN,
                "{method} {path} rejected a validly signed token with {status}"
            );
        }
    }

    #[tokio::test]
    async fn unknown_route_is_not_found() {
        let cli = client();
        assert_eq!(
            send(&cli, "GET", "/definitely/not/a/route", None).await,
            poem::http::StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn wrong_method_on_known_route_is_method_not_allowed() {
        let cli = client();
        assert_eq!(
            send(&cli, "POST", "/communities", None).await,
            poem::http::StatusCode::METHOD_NOT_ALLOWED
        );
    }

    #[tokio::test]
    async fn invalid_path_param_value_is_bad_request() {
        let cli = client();
        assert_eq!(
            send(&cli, "GET", "/thumbnails/not_a_real_type/x.jpg", None).await,
            poem::http::StatusCode::BAD_REQUEST,
            "a value outside the ThumbnailType enum should fail validation"
        );
        assert_eq!(
            send(&cli, "GET", "/thumbnails/small/x.jpg", None).await,
            poem::http::StatusCode::NOT_FOUND,
            "a well-formed request for a missing thumbnail is a 404, not an empty 200"
        );
    }

    #[tokio::test]
    async fn health_reports_degraded_without_failing_the_probe() {
        let cli = client();
        let started = std::time::Instant::now();
        let resp = cli.get("/health").send().await.0;
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "/health must read its preloaded snapshot instead of waiting on the dead test dependencies"
        );
        assert_eq!(
            resp.status(),
            poem::http::StatusCode::OK,
            "/health must stay 200 with its dependencies down"
        );

        let raw = resp.into_body().into_string().await.expect("a health body");
        let body: serde_json::Value = serde_json::from_str(&raw).expect("health should be JSON");
        let data = &body["data"];

        assert_eq!(data["response"], "degraded", "got {data:#}");
        assert_eq!(data["postgres"]["status"], "down");
        assert_eq!(data["redis"]["status"], "down");
        assert!(data["queues"]["heavy"].is_null(), "an unreachable redis is not an empty queue");
        assert!(data["queues"]["light"].is_null());
        assert!(
            data["queues"]["completed_heavy"].is_null() && data["queues"]["completed_light"].is_null(),
            "the job tally lives in redis too, so it is unknown rather than zero"
        );
        assert!(data["traffic"].is_null(), "the traffic counters live in redis, which is down");
        assert!(data["avg_graph"].is_null(), "the response-time graph lives in redis, which is down");
        assert!(data["qgis"]["wms"].is_null(), "second layer must not have been attempted");
        assert!(data["qgis"]["status"].is_string(), "qgis is always reported, never omitted");
    }

    async fn mcp(cli: &TestClient<impl poem::Endpoint>, body: serde_json::Value) -> (poem::http::StatusCode, serde_json::Value) {
        let resp = cli.post("/mcp")
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .0;
        let status = resp.status();
        let raw = resp.into_body().into_string().await.expect("an MCP body");
        let json = if raw.is_empty() { serde_json::Value::Null } else {
            serde_json::from_str(&raw).expect("MCP replies are JSON")
        };
        (status, json)
    }

    fn rpc(id: u64, method: &str, params: serde_json::Value) -> serde_json::Value {
        serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
    }

    #[tokio::test]
    async fn mcp_initialize_handshake() {
        let cli = client();
        let (status, body) = mcp(&cli, rpc(1, "initialize", serde_json::json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "route-test", "version": "0" },
        }))).await;
        assert_eq!(status, poem::http::StatusCode::OK);
        assert_eq!(body["id"], 1);
        assert_eq!(body["result"]["protocolVersion"], "2025-06-18");
        assert!(body["result"]["capabilities"]["tools"].is_object());

        let (status, body) = mcp(&cli, serde_json::json!({
            "jsonrpc": "2.0", "method": "notifications/initialized",
        })).await;
        assert_eq!(status, poem::http::StatusCode::ACCEPTED, "notifications get no reply");
        assert!(body.is_null());

        let (_, body) = mcp(&cli, rpc(2, "ping", serde_json::Value::Null)).await;
        assert_eq!(body["result"], serde_json::json!({}));
    }

    #[tokio::test]
    async fn mcp_rejects_malformed_messages() {
        let cli = client();
        assert_eq!(
            send(&cli, "GET", "/mcp", None).await,
            poem::http::StatusCode::METHOD_NOT_ALLOWED,
            "stateless transport: no SSE stream to open"
        );

        let resp = cli.post("/mcp").body("{not json").send().await.0;
        let raw = resp.into_body().into_string().await.unwrap();
        let body: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(body["error"]["code"], -32700);

        let (_, body) = mcp(&cli, serde_json::json!([rpc(1, "ping", serde_json::Value::Null)])).await;
        assert_eq!(body["error"]["code"], -32600, "batches are not part of the 2025-06 transport");

        let (_, body) = mcp(&cli, rpc(3, "resources/list", serde_json::Value::Null)).await;
        assert_eq!(body["error"]["code"], -32601);
        assert_eq!(body["id"], 3);
    }

    #[tokio::test]
    async fn mcp_lists_every_tool() {
        let cli = client();
        let (_, body) = mcp(&cli, rpc(1, "tools/list", serde_json::Value::Null)).await;
        let tools = body["result"]["tools"].as_array().expect("a tools array");
        assert_eq!(tools.len(), 46);
        for tool in tools {
            assert_eq!(tool["inputSchema"]["type"], "object", "{tool:#}");
            assert!(tool["description"].as_str().is_some_and(|d| !d.is_empty()), "{tool:#}");
            assert!(
                tool["annotations"]["title"].as_str().is_some_and(|title| !title.is_empty()),
                "{tool:#}",
            );
        }
    }

    #[test]
    fn mcp_tagged_routes_all_become_tools() {
        let spec: serde_json::Value = serde_json::from_str(&build_api_service().spec()).unwrap();
        let (tools, errors) = mcp::tools::tools_from_spec(&spec);
        assert!(errors.is_empty(), "Mcp-tagged routes that could not become tools: {errors:#?}");

        let tagged = spec["paths"].as_object().unwrap().values()
            .flat_map(|item| item.as_object().unwrap().values())
            .filter(|op| op["tags"].as_array().is_some_and(|t| t.iter().any(|t| t == "Mcp")))
            .count();
        assert_eq!(tools.len(), tagged);
        assert!(tools.iter().any(|t| t.name == "list_servers"), "INSTRUCTIONS points clients at list_servers");
    }

    #[tokio::test]
    async fn mcp_tool_call_dispatches_to_route() {
        let cli = client();
        let (status, body) = mcp(&cli, rpc(7, "tools/call", serde_json::json!({
            "name": "get_player_detail",
            "arguments": { "server_id": "1", "player_id": "76561198000000001" },
        }))).await;
        assert_eq!(status, poem::http::StatusCode::OK);
        assert!(body["error"].is_null(), "{body:#}");
        assert_eq!(body["result"]["isError"], true, "{body:#}");
        let text = body["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.to_lowercase().contains("not found"), "got {text:?}");
    }

    #[tokio::test]
    async fn mcp_radar_tool_is_listed_and_validates() {
        let cli = client();
        let (_, body) = mcp(&cli, rpc(1, "tools/list", serde_json::Value::Null)).await;
        let radar = body["result"]["tools"].as_array().unwrap().iter()
            .find(|t| t["name"] == "get_radar_map")
            .expect("get_radar_map is listed");
        assert_eq!(radar["inputSchema"]["required"], serde_json::json!(["server_id"]));

        let (_, body) = mcp(&cli, rpc(2, "tools/call", serde_json::json!({
            "name": "get_radar_map", "arguments": { "server_id": "1" },
        }))).await;
        assert_eq!(body["result"]["isError"], true, "{body:#}");
        assert_eq!(body["result"]["content"][0]["text"], "Server not found");

        let (_, body) = mcp(&cli, rpc(3, "tools/call", serde_json::json!({
            "name": "get_radar_map", "arguments": { "server_id": "1", "layers": "anything" },
        }))).await;
        assert_eq!(body["error"]["code"], -32602, "arbitrary WMS params are refused: {body:#}");
    }

    #[tokio::test]
    async fn mcp_tool_call_rejects_invalid_params() {
        let cli = client();
        for params in [
            serde_json::json!({ "name": "drop_tables", "arguments": {} }),
            serde_json::json!({ "name": "get_map_info", "arguments": { "map_name": "ze_x" } }),
            serde_json::json!({ "name": "get_map_info", "arguments": "gfl" }),
        ] {
            let (_, body) = mcp(&cli, rpc(1, "tools/call", params.clone())).await;
            assert_eq!(body["error"]["code"], -32602, "{params} gave {body:#}");
        }
    }

    const VIEW_ROUTES: &[&str] = &["/views/players/76561198000000001", "/views/maps/ze_test_map_v1"];

    #[tokio::test]
    async fn view_routes_require_the_view_secret() {
        let cli = client();
        let body = serde_json::json!({ "ip": "1.2.3.4", "user_agent": "Mozilla/5.0" }).to_string();
        for &path in VIEW_ROUTES {
            for (secret, case) in [(None, "no secret"), (Some("wrong"), "a wrong secret"), (Some(TEST_SECRET), "the NextAuth secret")] {
                let builder = cli.post(path).header("Content-Type", "application/json").body(body.clone());
                let builder = match secret {
                    Some(secret) => builder.header("X-View-Secret", secret),
                    None => builder,
                };
                assert_eq!(
                    builder.send().await.0.status(),
                    poem::http::StatusCode::FORBIDDEN,
                    "POST {path} should reject {case}",
                );
            }

            let status = cli.post(path)
                .header("Content-Type", "application/json")
                .header("X-View-Secret", TEST_VIEW_SECRET)
                .body(body.clone())
                .send().await.0.status();
            assert_eq!(status, poem::http::StatusCode::OK, "POST {path} should pass the secret and reach the database");

            assert_eq!(
                send(&cli, "GET", path, None).await,
                poem::http::StatusCode::METHOD_NOT_ALLOWED,
                "views are only ever recorded, never read on their own",
            );
        }
    }

    #[test]
    fn view_routes_are_internal_and_not_tools() {
        let spec: serde_json::Value = serde_json::from_str(&build_api_service().spec()).unwrap();
        for path in ["/views/players/{player_id}", "/views/maps/{map_name}"] {
            let op = &spec["paths"][path]["post"];
            assert!(op.is_object(), "expected POST {path} in the spec");
            assert!(
                !op["tags"].as_array().unwrap().iter().any(|t| t == "Mcp"),
                "POST {path} writes, so it must never be an MCP tool",
            );
        }
    }

    #[tokio::test]
    async fn database_free_route_succeeds() {
        let cli = client();
        assert_eq!(
            send(&cli, "GET", "/accounts/me/push/vapid-public-key", None).await,
            poem::http::StatusCode::OK
        );
    }
}

fn raise_open_file_limit() {
    // SAFETY: `getrlimit`/`setrlimit` on a zeroed
    unsafe {
        let mut limits: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limits) != 0 {
            tracing::warn!("Couldn't read RLIMIT_NOFILE: {}", std::io::Error::last_os_error());
            return;
        }
        if limits.rlim_cur >= limits.rlim_max {
            return;
        }
        let previous = limits.rlim_cur;
        limits.rlim_cur = limits.rlim_max;
        if libc::setrlimit(libc::RLIMIT_NOFILE, &limits) != 0 {
            tracing::warn!("Couldn't raise RLIMIT_NOFILE: {}", std::io::Error::last_os_error());
        } else {
            tracing::info!("Raised open-file limit from {} to {}", previous, limits.rlim_max);
        }
    }
}

fn generate_mcp_docs(force: bool) -> Result<(), String> {
    let spec: serde_json::Value = serde_json::from_str(&build_api_service().spec())
        .map_err(|error| format!("OpenAPI generated invalid JSON: {error}"))?;
    let generated = mcp::tools::generated_docs_from_spec(&spec)
        .map_err(|errors| errors.join("\n"))?;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/mcp/tool_docs.json");
    let docs = if force {
        generated
    } else {
        let existing = std::fs::read_to_string(&path)
            .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
        let existing: serde_json::Value = serde_json::from_str(&existing)
            .map_err(|error| format!("Could not parse {}: {error}", path.display()))?;
        mcp::tools::merge_generated_docs(generated, &existing)
    };
    let mut contents = serde_json::to_string_pretty(&docs)
        .map_err(|error| format!("Could not serialize MCP docs: {error}"))?;
    contents.push('\n');
    std::fs::write(&path, contents)
        .map_err(|error| format!("Could not write {}: {error}", path.display()))?;
    println!("{} {}", if force { "Regenerated" } else { "Synchronized" }, path.display());
    Ok(())
}

fn main(){
    if env::args().nth(1).as_deref() == Some("generate-mcp-docs") {
        let mut options = env::args().skip(2);
        let force = match (options.next().as_deref(), options.next()) {
            (None, None) => false,
            (Some("--force"), None) => true,
            _ => {
                eprintln!("Usage: cargo run -- generate-mcp-docs [--force]");
                std::process::exit(2);
            }
        };
        if let Err(error) = generate_mcp_docs(force) {
            eprintln!("Could not generate MCP docs:\n{error}");
            std::process::exit(1);
        }
        return;
    }
    dotenv().ok();
    raise_open_file_limit();
    if env::var_os("RUST_LOG").is_none() {
        unsafe{
            env::set_var("RUST_LOG", "poem=debug");
        }
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            run_main().await
        });
}
