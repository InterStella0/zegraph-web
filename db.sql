CREATE EXTENSION IF NOT EXISTS pg_trgm;
CREATE EXTENSION "uuid-ossp";
CREATE EXTENSION IF NOT EXISTS btree_gist;
CREATE EXTENSION IF NOT EXISTS postgis;
CREATE EXTENSION "pg_cron"; -- only do THIS ONE EXTENSION on your selected database for PG_CRON extension

CREATE TABLE player(
    player_id VARCHAR(100) PRIMARY KEY,
    player_name TEXT NOT NULL,
    location_code JSONB,
    location GEOMETRY,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    associated_player_id VARCHAR(100) REFERENCES player(player_id) ON DELETE SET NULL,
    merged_at TIMESTAMP WITH TIME ZONE
);
CREATE INDEX idx_player_name_trgm ON player USING gin (lower(player_name) gin_trgm_ops);

CREATE INDEX idx_player_associated ON player (associated_player_id)
    WHERE associated_player_id IS NOT NULL;

CREATE INDEX idx_player_canonical ON player (COALESCE(associated_player_id, player_id));

CREATE TABLE player_activity(
    player_id VARCHAR(100) REFERENCES player(player_id) ON DELETE CASCADE,
    event_name VARCHAR(10) NOT NULL,
    event_value TEXT NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX idx_player_activity_player ON player_activity (player_id, event_name, created_at);
CREATE TABLE community(
    community_id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    community_name TEXT,
    community_shorten_name VARCHAR(20),
    community_icon_url TEXT
);
CREATE TABLE server_browser(
    ip TEXT NOT NULL,
    port SMALLINT NOT NULL,
    tracking BOOLEAN NOT NULL DEFAULT TRUE,
    cooldown_type VARCHAR(20) NOT NULL DEFAULT 'unknown' CHECK (cooldown_type IN ('unknown', 'datetime', 'map_count')),
    aggressive BOOLEAN NOT NULL DEFAULT FALSE,
    failed_counter INTEGER NOT NULL DEFAULT 0,
    UNIQUE(ip, port)
);
CREATE TABLE server(
    server_id VARCHAR(100) PRIMARY KEY,
    server_name TEXT,
    server_ip VARCHAR(100),
    server_fullname TEXT,
    server_port INTEGER,
    max_players SMALLINT,
    online BOOLEAN DEFAULT false,
    community_id UUID REFERENCES community(community_id) ON DELETE SET NULL,
    readable_link VARCHAR(20) UNIQUE,
    last_polled_at TIMESTAMPTZ,
    tracking_since TIMESTAMPTZ,
    external_source_url TEXT
);

CREATE TABLE server_fetch_status (
    fetch_id BIGSERIAL PRIMARY KEY,
    server_id VARCHAR(100) NOT NULL REFERENCES server(server_id) ON DELETE CASCADE,
    op_name VARCHAR(20) NOT NULL,
    source_name VARCHAR(20) NOT NULL,
    fetched_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    ok BOOLEAN NOT NULL,
    error TEXT
);
CREATE INDEX idx_server_fetch_status_server_time
    ON server_fetch_status (server_id, fetched_at DESC);
CREATE INDEX idx_server_fetch_status_op_source_time
    ON server_fetch_status (server_id, op_name, source_name, fetched_at DESC);


CREATE TABLE server_metadata(
    server_id VARCHAR(100) REFERENCES server(server_id) ON DELETE CASCADE,
    server_website VARCHAR(500),
    server_discord_link VARCHAR(100),
    server_source VARCHAR(100),
    timezone VARCHAR(50),
    game VARCHAR(15) DEFAULT '730_cs2',
    source_by_id BOOLEAN DEFAULT FALSE
);
CREATE TABLE player_admin(
    server_id VARCHAR(100) REFERENCES server(server_id) ON DELETE CASCADE,
    player_id VARCHAR(100) REFERENCES player(player_id) ON DELETE CASCADE,
    UNIQUE(player_id, server_id)
);
CREATE TABLE player_server_activity(
    player_id VARCHAR(100) REFERENCES player(player_id) ON DELETE CASCADE,
    server_id VARCHAR(100) REFERENCES server(server_id) ON DELETE CASCADE,
    event_name VARCHAR(10) NOT NULL,
    event_value TEXT NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP
);
CREATE TABLE discord_user(
    user_id BIGINT PRIMARY KEY,
    display_name VARCHAR(100),
    avatar TEXT,
    joined_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE player_user(
    user_id BIGINT REFERENCES discord_user ON DELETE CASCADE,
    player_id VARCHAR(100) REFERENCES player ON DELETE CASCADE,
    UNIQUE(user_id, player_id)
);

CREATE TABLE admin_join_mention(
    user_id BIGINT REFERENCES discord_user(user_id) ON DELETE CASCADE,
    server_id VARCHAR(100) REFERENCES server(server_id) ON DELETE CASCADE,
    guild_id BIGINT NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(user_id, guild_id, server_id)
);

CREATE TABLE server_map_played(
    time_id SERIAL PRIMARY KEY,
    server_id VARCHAR(100) NOT NULL REFERENCES server(server_id) ON DELETE CASCADE,
    map VARCHAR(100) NOT NULL,
    player_count INT NOT NULL,
    started_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    ended_at TIMESTAMP WITH TIME ZONE
);
CREATE INDEX idx_sm_server_time ON server_map_played(server_id, started_at, ended_at);
CREATE INDEX idx_smp_timerange ON server_map_played
    USING gist (server_id, map, tstzrange(started_at, ended_at));


-- REQUIRED FORCE AS RELYING ON A PROCESS IS UNRELIABLE
CREATE OR REPLACE FUNCTION close_previous_maps()
RETURNS TRIGGER AS $$
BEGIN
UPDATE server_map_played
SET ended_at = CURRENT_TIMESTAMP
WHERE server_id = NEW.server_id
  AND ended_at IS NULL;

RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER trg_close_previous_maps
    BEFORE INSERT ON server_map_played
    FOR EACH ROW
    EXECUTE FUNCTION close_previous_maps();


CREATE TABLE admin_info(
    admin_id BIGINT PRIMARY KEY,
    admin_name VARCHAR(1000) NOT NULL,
    avatar_id VARCHAR(1000),
    permissions BIGINT,
    last_update TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE server_infractions(
    infraction_id VARCHAR(100) NOT NULL UNIQUE,  -- nide/skial insert with ON CONFLICT (infraction_id)
    source TEXT NOT NULL,
    payload JSONB NOT NULL,
    created TIMESTAMP WITH TIME ZONE NOT NULL,
    message_url TEXT,
    pending_update BOOLEAN NOT NULL DEFAULT false
);
CREATE INDEX server_infractions_gs_id_idx ON server_infractions ((payload->'player'->>'gs_id'));
CREATE INDEX server_infractions_steam64_id_idx ON server_infractions ((payload->>'steam64_id'));

CREATE TABLE player_server_session(
    session_id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    player_id VARCHAR(100) REFERENCES player(player_id) ON DELETE CASCADE NOT NULL,
    server_id VARCHAR(100) REFERENCES server(server_id) ON DELETE CASCADE NOT NULL,
    started_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP NOT NULL,
    ended_at TIMESTAMP WITH TIME ZONE,
    last_verified TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX idx_pss_timerange ON player_server_session
    USING gist (server_id, tstzrange(started_at, ended_at));

CREATE INDEX idx_session_times
    ON player_server_session (started_at, ended_at);

CREATE INDEX idx_player_id
    ON player_server_session (player_id);

CREATE INDEX idx_player_server_session_server_id_player_id_started_ended
    ON player_server_session (server_id, player_id, started_at, ended_at);

CREATE INDEX idx_player_server_session_started_at
    ON player_server_session (started_at);

CREATE INDEX idx_pss_server_time_player
    ON player_server_session (server_id, started_at, ended_at, player_id);

CREATE INDEX idx_pss_live
    ON player_server_session (server_id, last_verified DESC)
    INCLUDE (session_id, player_id, started_at)
    WHERE ended_at IS NULL;


CREATE INDEX idx_pss_player_last_completed
    ON player_server_session (player_id, ended_at DESC)
    WHERE ended_at IS NOT NULL;


CREATE TABLE player_bot(
    player_id VARCHAR(100) PRIMARY KEY REFERENCES player(player_id) ON DELETE CASCADE,
    is_bot BOOLEAN NOT NULL DEFAULT TRUE,       -- false = manually whitelisted
    reason VARCHAR(20) NOT NULL,                -- 'sessions' | 'presence' | 'manual'
    detected_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE VIEW bot_player AS
    SELECT player_id FROM player_bot WHERE is_bot;

CREATE TABLE server_map
(
    server_id VARCHAR(100) NOT NULL REFERENCES server(server_id) ON DELETE CASCADE,
    map text NOT NULL,
    first_occurrence timestamp with time zone NOT NULL DEFAULT CURRENT_TIMESTAMP,
    cleared_at timestamp with time zone,
    is_tryhard boolean,
    is_casual boolean,
    cooldown DOUBLE PRECISION,
    current_cooldown TIMESTAMP WITH TIME ZONE,
    pending_cooldown boolean DEFAULT FALSE,
    no_noms boolean NOT NULL DEFAULT FALSE,
    workshop_id BIGINT,
    resolved_workshop_id BIGINT,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    min_players SMALLINT DEFAULT 0,
    max_players SMALLINT,
    removed BOOLEAN NOT NULL DEFAULT FALSE,
    map_left INTEGER,
    map_left_last_update TIMESTAMP WITH TIME ZONE,
    nom_available_from TIME,
    nom_available_until TIME,
    available BOOLEAN DEFAULT TRUE,
    PRIMARY KEY (server_id, map)
);

CREATE TABLE map_music (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    music_name TEXT NOT NULL UNIQUE,
    duration DOUBLE PRECISION,
    youtube_music TEXT,
    source TEXT NOT NULL,
    tried_searching BOOLEAN NOT NULL DEFAULT false,
    yt_source BIGINT NOT NULL DEFAULT 0,  -- 0 is the bot's pick, else the steam id of whoever set it
    yt_check TEXT,  -- how the bot's pick got checked (pollings/music.py CHECK_*), NULL is not yet
    yt_confidence DOUBLE PRECISION,  -- jev's, when jev decided
    yt_checked_at TIMESTAMP WITH TIME ZONE,
    yt_previous TEXT  -- the pick the check replaced, to look back at or undo
);

CREATE TABLE associated_map_music (
    id SERIAL PRIMARY KEY,
    map_music_id UUID NOT NULL REFERENCES map_music(id) ON DELETE CASCADE,
    map_name TEXT NOT NULL,
    tags TEXT[] NOT NULL
);


CREATE SCHEMA website;

CREATE TABLE website.discord_user(
    user_id BIGINT PRIMARY KEY REFERENCES discord_user(user_id) ON DELETE CASCADE NOT NULL,
    refresh_token TEXT
);

CREATE TYPE community_visibility_state_enum AS ENUM (
    'Private',
    'FriendsOnly',
    'Public'
);

CREATE TYPE persona_state_enum AS ENUM (
    'Offline',
    'Online',
    'Busy',
    'Away',
    'Snooze',
    'LookingToTrade',
    'LookingToPlay'
);


CREATE TABLE website.steam_user (
    user_id BIGINT PRIMARY KEY,
    community_visibility_state community_visibility_state_enum NOT NULL,
    profile_state INTEGER NOT NULL,
    persona_name TEXT NOT NULL,
    profile_url TEXT NOT NULL,
    avatar TEXT NOT NULL,
    avatar_medium TEXT NOT NULL,
    avatar_full TEXT NOT NULL,
    avatar_hash TEXT NOT NULL,
    last_log_off BIGINT NOT NULL,
    persona_state persona_state_enum NOT NULL,
    primary_clan_id TEXT NOT NULL,
    time_created BIGINT NOT NULL,
    persona_state_flags INTEGER NOT NULL,
    comment_permission BOOLEAN NOT NULL,
    -- Last playerdb.co pull of name/avatar; NULL means never, so /accounts/me refreshes it.
    refreshed_at TIMESTAMPTZ
);

CREATE TABLE website.user_favorite_maps (
    user_id BIGINT REFERENCES website.steam_user(user_id) ON DELETE CASCADE,
    server_id VARCHAR(100),
    map TEXT,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (user_id, server_id, map),
    FOREIGN KEY (server_id, map)
        REFERENCES server_map(server_id, map)
        ON DELETE CASCADE
);

-- Favorites on the global /maps page, keyed by map name across every server. No FK on map,
-- since no table is uniquely keyed by map name; the admin map delete cleans these up instead.
CREATE TABLE website.user_favorite_global_maps (
    user_id BIGINT REFERENCES website.steam_user(user_id) ON DELETE CASCADE,
    map TEXT NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (user_id, map)
);

CREATE TABLE website.player_views (
    player_id VARCHAR(100) PRIMARY KEY REFERENCES player(player_id) ON DELETE CASCADE,
    views BIGINT NOT NULL DEFAULT 0
);

CREATE TABLE website.map_views (
    map TEXT PRIMARY KEY,
    views BIGINT NOT NULL DEFAULT 0
);


CREATE TABLE IF NOT EXISTS website.map_3d_model (
    id SERIAL PRIMARY KEY,
    map_name VARCHAR(255) NOT NULL,
    res_type VARCHAR(10) NOT NULL CHECK (res_type IN ('low', 'high')),
    credit TEXT,
    link_path TEXT NOT NULL,
    uploaded_by BIGINT REFERENCES website.steam_user(user_id) ON DELETE SET NULL,
    file_size BIGINT NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(map_name, res_type)
);

CREATE INDEX idx_map_3d_model_map_name ON website.map_3d_model(map_name);
CREATE INDEX idx_map_3d_model_uploaded_by ON website.map_3d_model(uploaded_by);

COMMENT ON TABLE website.map_3d_model IS 'Stores metadata for uploaded 3D models (.glb files) for maps';
COMMENT ON COLUMN website.map_3d_model.res_type IS 'Resolution type: low or high';
COMMENT ON COLUMN website.map_3d_model.credit IS 'Optional credit/attribution for the model author';
COMMENT ON COLUMN website.map_3d_model.link_path IS 'File path on disk (e.g., maps/{map_name}/{map_name}_d_c_{res_type}.glb)';
COMMENT ON COLUMN website.map_3d_model.file_size IS 'File size in bytes';


CREATE TABLE IF NOT EXISTS website.character_3d_model (
    id SERIAL PRIMARY KEY,
    model_id VARCHAR(255) NOT NULL,
    name VARCHAR(255),
    server_id VARCHAR(100) NOT NULL REFERENCES server(server_id) ON DELETE CASCADE,
    credit TEXT,
    link_path TEXT NOT NULL,
    uploaded_by BIGINT REFERENCES website.steam_user(user_id) ON DELETE SET NULL,
    file_size BIGINT NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    thumbnail_path TEXT,
    UNIQUE(server_id, model_id)
);

CREATE INDEX IF NOT EXISTS idx_character_3d_model_model_id ON website.character_3d_model(model_id);
CREATE INDEX IF NOT EXISTS idx_character_3d_model_uploaded_by ON website.character_3d_model(uploaded_by);

COMMENT ON TABLE website.character_3d_model IS 'Stores metadata for uploaded 3D character models (.glb files)';
COMMENT ON COLUMN website.character_3d_model.model_id IS 'Character model identifier used for file paths and URLs (e.g., zombie_runner)';
COMMENT ON COLUMN website.character_3d_model.name IS 'Human-readable display name (e.g., Zombie Runner)';
COMMENT ON COLUMN website.character_3d_model.server_id IS 'Server this character model belongs to';
COMMENT ON COLUMN website.character_3d_model.credit IS 'Optional credit/attribution for the model author';
COMMENT ON COLUMN website.character_3d_model.link_path IS 'File path or URL for the model';
COMMENT ON COLUMN website.character_3d_model.file_size IS 'File size in bytes';


CREATE TABLE IF NOT EXISTS website.user_refresh_tokens (
    user_id BIGINT PRIMARY KEY REFERENCES discord_user(user_id) ON DELETE CASCADE NOT NULL,
    refresh_token_hash VARCHAR(64) NOT NULL,
    expires_at TIMESTAMP WITH TIME ZONE NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT current_timestamp,
    updated_at TIMESTAMP WITH TIME ZONE DEFAULT current_timestamp,
    device_id TEXT NOT NULL,
    UNIQUE (user_id, device_id)
);

CREATE INDEX IF NOT EXISTS idx_refresh_tokens_expires_at
    ON website.user_refresh_tokens(expires_at);

CREATE OR REPLACE FUNCTION cleanup_expired_refresh_tokens()
    RETURNS INTEGER AS $$
    DECLARE
    deleted_count INTEGER;
    BEGIN
        DELETE FROM website.user_refresh_tokens
        WHERE expires_at < NOW();

        GET DIAGNOSTICS deleted_count = ROW_COUNT;
        RETURN deleted_count;
    END;
$$ LANGUAGE plpgsql;


CREATE TABLE website.player_server_worker(
    player_id VARCHAR(100) REFERENCES player(player_id) ON DELETE CASCADE NOT NULL,
    server_id VARCHAR(100) REFERENCES server(server_id) ON DELETE CASCADE NOT NULL,
    type VARCHAR(30) NOT NULL,
    last_calculated UUID REFERENCES player_server_session(session_id) ON DELETE CASCADE NOT NULL,
    PRIMARY KEY(player_id, server_id, type)
);

CREATE TABLE website.player_server_relationship(
    player_id VARCHAR(100) REFERENCES player(player_id) ON DELETE CASCADE NOT NULL,
    server_id VARCHAR(100) REFERENCES server(server_id) ON DELETE CASCADE NOT NULL,
    meet_player_id VARCHAR(100) REFERENCES player(player_id) ON DELETE CASCADE NOT NULL,
    total_time_together INTERVAL NOT NULL,
    last_seen TIMESTAMP WITH TIME ZONE NOT NULL,
    PRIMARY KEY(player_id, server_id, meet_player_id)
);

CREATE TABLE website.player_playtime(
    server_id VARCHAR(100) REFERENCES server(server_id) ON DELETE CASCADE NOT NULL,
    player_id VARCHAR(100) REFERENCES player(player_id) ON DELETE CASCADE NOT NULL,
    total_playtime INTERVAL NOT NULL DEFAULT INTERVAL '0 seconds',
    casual_playtime INTERVAL NOT NULL DEFAULT INTERVAL '0 seconds',
    tryhard_playtime INTERVAL NOT NULL DEFAULT INTERVAL '0 seconds',
    mixed_playtime INTERVAL NOT NULL DEFAULT INTERVAL '0 seconds',
    playtime_correction INTERVAL NOT NULL DEFAULT INTERVAL '0 seconds',
    tracked_playtime INTERVAL NOT NULL DEFAULT INTERVAL '0 seconds',
    category VARCHAR(8),
    sum_key TEXT,
    PRIMARY KEY(player_id, server_id)
);

CREATE TABLE website.player_external_playtime(
    player_id VARCHAR(100) REFERENCES player(player_id) ON DELETE CASCADE NOT NULL,
    server_id VARCHAR(100) REFERENCES server(server_id) ON DELETE CASCADE NOT NULL,
    source TEXT NOT NULL,
    external_total INTERVAL NOT NULL,
    fetched_at TIMESTAMP WITH TIME ZONE NOT NULL,
    playtime_correction INTERVAL NOT NULL,
    PRIMARY KEY(player_id, server_id)
);

CREATE TABLE website.player_global_playtime(
    player_id VARCHAR(100) PRIMARY KEY REFERENCES player(player_id) ON DELETE CASCADE,
    total_playtime INTERVAL NOT NULL DEFAULT INTERVAL '0 seconds',
    casual_playtime INTERVAL NOT NULL DEFAULT INTERVAL '0 seconds',
    tryhard_playtime INTERVAL NOT NULL DEFAULT INTERVAL '0 seconds',
    category VARCHAR(8),
    server_count INT NOT NULL DEFAULT 0,
    community_count INT NOT NULL DEFAULT 0,
    global_rank BIGINT,
    casual_rank BIGINT,
    tryhard_rank BIGINT,
    rank_calculated_at TIMESTAMP WITH TIME ZONE,
    calculated_at TIMESTAMP WITH TIME ZONE,
    synced_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX player_global_playtime_total_idx ON website.player_global_playtime(total_playtime DESC);


CREATE TABLE website.kofi_donors (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    display_name TEXT NOT NULL,
    amount      NUMERIC(10, 2) NOT NULL DEFAULT 0,
    message     TEXT,
    donated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);


CREATE TABLE website.special_thanks (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    display_name TEXT NOT NULL,
    description  TEXT NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()
);


CREATE TABLE website.server_recap (
    server_id    VARCHAR(100) NOT NULL REFERENCES server(server_id) ON DELETE CASCADE,
    year         SMALLINT NOT NULL,
    recap        JSONB NOT NULL,
    generated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (server_id, year)
);


CREATE TABLE website.discord_guild_stats (
    guild_id     BIGINT PRIMARY KEY,
    member_count INT NOT NULL,
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()
);


CREATE TABLE website.ze_community_links (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name        TEXT NOT NULL,
    url         TEXT NOT NULL,
    description TEXT,
    sort_order  INT NOT NULL DEFAULT 0,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);



CREATE TABLE website.player_map_time(
    server_id VARCHAR(100) REFERENCES server(server_id) ON DELETE CASCADE NOT NULL,
    player_id VARCHAR(100) REFERENCES player(player_id) ON DELETE CASCADE NOT NULL,
    map VARCHAR(100) NOT NULL,
    total_playtime INTERVAL NOT NULL DEFAULT INTERVAL '0 seconds',
    PRIMARY KEY(player_id, server_id, map)
);

CREATE TABLE website.map_analyze(
    server_id VARCHAR(100),
    map TEXT,
    total_playtime INTERVAL NOT NULL DEFAULT INTERVAL '0 seconds',
    total_sessions INT NOT NULL DEFAULT 0,
    unique_players INT NOT NULL DEFAULT 0,
    cum_player_hours INTERVAL NOT NULL DEFAULT INTERVAL '0 seconds',
    last_played TIMESTAMP WITH TIME ZONE NOT NULL,
    last_played_ended TIMESTAMP WITH TIME ZONE,
    dropoff_rate DOUBLE PRECISION DEFAULT 0,
    avg_playtime_before_quitting INTERVAL NOT NULL DEFAULT INTERVAL '0 seconds',
    avg_players_per_session DOUBLE PRECISION DEFAULT 0,
    PRIMARY KEY (server_id, map),
    FOREIGN KEY (server_id, map) REFERENCES server_map(server_id, map) ON DELETE CASCADE
);

-- Distinct players per map across every server, alts merged. Upserted by the MapAnalyze worker
-- whenever the map ends on any server; summing map_analyze.unique_players would double count.
CREATE TABLE website.global_map_analyze(
    map TEXT PRIMARY KEY,
    unique_players INT NOT NULL DEFAULT 0,
    calculated_at TIMESTAMP WITH TIME ZONE NOT NULL
);


CREATE TABLE website.map_session_distribution(
    server_id VARCHAR(100),
    map TEXT,
    session_range TEXT,
    session_count INT NOT NULL,
    PRIMARY KEY (server_id, map, session_range),
    FOREIGN KEY (server_id, map) REFERENCES server_map(server_id, map) ON DELETE CASCADE
);
CREATE TYPE announcement_type_enum AS ENUM (
    'Rich',
    'Basic'
);

CREATE TABLE website.announce(
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    text TEXT NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT current_timestamp,
    show BOOLEAN NOT NULL DEFAULT TRUE,
    type announcement_type_enum NOT NULL DEFAULT 'Basic',
    title TEXT,
    published_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    expires_at TIMESTAMP WITH TIME ZONE
);
CREATE MATERIALIZED VIEW website.player_playtime_ranks AS
SELECT player_id,
       server_id,
       RANK() OVER (PARTITION BY server_id ORDER BY total_playtime DESC) AS playtime_rank,
       RANK() OVER (PARTITION BY server_id ORDER BY casual_playtime DESC) AS casual_rank,
       RANK() OVER (PARTITION BY server_id ORDER BY tryhard_playtime DESC) AS tryhard_rank,
       RANK() OVER (PARTITION BY server_id ORDER BY mixed_playtime DESC) AS mixed_rank
FROM website.player_playtime pp
WHERE NOT EXISTS (SELECT 1 FROM bot_player b WHERE b.player_id = pp.player_id);

CREATE UNIQUE INDEX CONCURRENTLY player_playtime_ranks_idx
    ON website.player_playtime_ranks (player_id, server_id);


CREATE MATERIALIZED VIEW website.player_map_rank AS
SELECT
    server_id,
    player_id,
    map,
    RANK() OVER (
    PARTITION BY server_id, map
    ORDER BY total_playtime DESC
  ) AS map_rank
FROM website.player_map_time pmt
WHERE NOT EXISTS (SELECT 1 FROM bot_player b WHERE b.player_id = pmt.player_id);
CREATE UNIQUE INDEX CONCURRENTLY player_map_rank_idx
    ON website.player_map_rank (server_id, map, player_id);

CREATE MATERIALIZED VIEW website.player_community_ranks AS
WITH totals AS (
    SELECT s.community_id,
           COALESCE(p.associated_player_id, p.player_id) AS player_id,
           SUM(pp.total_playtime) AS total_playtime
    FROM website.player_playtime pp
    JOIN player p ON p.player_id = pp.player_id
    JOIN server s ON s.server_id = pp.server_id
    WHERE s.community_id IS NOT NULL
      AND NOT EXISTS (SELECT 1 FROM bot_player b WHERE b.player_id = pp.player_id)
    GROUP BY 1, 2
    HAVING SUM(pp.total_playtime) > INTERVAL '0'
)
SELECT community_id,
       player_id,
       total_playtime,
       RANK() OVER (PARTITION BY community_id ORDER BY total_playtime DESC)::INT AS playtime_rank,
       COUNT(*) OVER (PARTITION BY community_id)::INT AS total_players
FROM totals;
CREATE UNIQUE INDEX CONCURRENTLY player_community_ranks_idx
    ON website.player_community_ranks (player_id, community_id);

CREATE MATERIALIZED VIEW website.player_global_map_rank AS
WITH totals AS (
    SELECT pmt.map,
           COALESCE(p.associated_player_id, p.player_id) AS player_id,
           SUM(pmt.total_playtime) AS total_playtime
    FROM website.player_map_time pmt
    JOIN server_map sm ON sm.server_id = pmt.server_id AND sm.map = pmt.map
    JOIN player p ON p.player_id = pmt.player_id
    WHERE NOT EXISTS (SELECT 1 FROM bot_player b WHERE b.player_id = pmt.player_id)
    GROUP BY 1, 2
)
SELECT map,
       player_id,
       total_playtime,
       ROW_NUMBER() OVER (PARTITION BY map ORDER BY total_playtime DESC, player_id)::INT AS map_rank,
       COUNT(*) OVER (PARTITION BY map)::INT AS total_players
FROM totals;
CREATE UNIQUE INDEX CONCURRENTLY player_global_map_rank_idx
    ON website.player_global_map_rank (player_id, map);

CREATE TABLE website.user_roles (
    user_id BIGINT REFERENCES website.steam_user(user_id) ON DELETE CASCADE,
    role VARCHAR(20) NOT NULL CHECK (role IN ('superuser', 'community_admin', 'regular', 'map_manager')),
    community_id UUID REFERENCES community(community_id) ON DELETE CASCADE,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(user_id, community_id),
    CONSTRAINT role_community_check CHECK (
        (role = 'community_admin' AND community_id IS NOT NULL) OR
        (role IN ('superuser', 'regular', 'map_manager') AND community_id IS NULL)
        )
);

CREATE INDEX idx_user_roles_user_id ON website.user_roles(user_id);
CREATE INDEX idx_user_roles_community ON website.user_roles(community_id) WHERE community_id IS NOT NULL;

CREATE TABLE website.audit_logs (
    id BIGSERIAL PRIMARY KEY,
    category VARCHAR(40) NOT NULL,       -- 'map_metadata' (extensible: future categories)
    action VARCHAR(40) NOT NULL,         -- 'update_global' | 'update_server' | 'delete_map'
    map_name TEXT,                       -- nullable so future non-map categories fit
    server_id VARCHAR(100),              -- set for per-server edits; no FK so audit survives server deletion
    user_id BIGINT NOT NULL,             -- actor steam id; no FK so audit survives user deletion
    changes JSONB NOT NULL DEFAULT '{}'::jsonb,  -- { "<field>": {"old": <json>, "new": <json>} }
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX idx_audit_logs_category_created ON website.audit_logs (category, created_at DESC);
CREATE INDEX idx_audit_logs_map_created ON website.audit_logs (map_name, created_at DESC) WHERE map_name IS NOT NULL;

CREATE TABLE website.user_anonymization (
    user_id BIGINT REFERENCES website.steam_user(user_id) ON DELETE CASCADE,
    community_id UUID REFERENCES community(community_id) ON DELETE CASCADE,
    anonymized BOOLEAN NOT NULL DEFAULT FALSE,
    hide_location BOOLEAN NOT NULL DEFAULT FALSE,
    updated_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (user_id, community_id)
);

CREATE INDEX idx_user_anonymization_user ON website.user_anonymization(user_id);
CREATE INDEX idx_user_anonymization_community ON website.user_anonymization(community_id);

CREATE INDEX idx_user_anon_user_text_community
    ON website.user_anonymization ((user_id::text), community_id);

CREATE OR REPLACE FUNCTION update_anonymization_timestamp()
RETURNS TRIGGER AS $$
BEGIN
    NEW.updated_at = CURRENT_TIMESTAMP;
RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER update_user_anonymization_timestamp
    BEFORE UPDATE ON website.user_anonymization
    FOR EACH ROW
    EXECUTE FUNCTION update_anonymization_timestamp();

-- Applies to every community, present and future. Read through effective_user_anonymization.
CREATE TABLE website.user_global_anonymization (
    user_id BIGINT PRIMARY KEY REFERENCES website.steam_user(user_id) ON DELETE CASCADE,
    anonymized BOOLEAN NOT NULL DEFAULT FALSE,
    hide_location BOOLEAN NOT NULL DEFAULT FALSE,
    updated_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX idx_user_global_anon_user_text
    ON website.user_global_anonymization ((user_id::text));

CREATE TRIGGER update_user_global_anonymization_timestamp
    BEFORE UPDATE ON website.user_global_anonymization
    FOR EACH ROW
    EXECUTE FUNCTION update_anonymization_timestamp();

-- Per-community settings OR'd with the global one; every privacy read goes through this.
CREATE VIEW website.effective_user_anonymization AS
SELECT ua.user_id,
       ua.community_id,
       ua.anonymized OR COALESCE(g.anonymized, FALSE) AS anonymized,
       ua.hide_location OR COALESCE(g.hide_location, FALSE) AS hide_location
FROM website.user_anonymization ua
LEFT JOIN website.user_global_anonymization g ON g.user_id = ua.user_id
UNION ALL
SELECT g.user_id, c.community_id, g.anonymized, g.hide_location
FROM website.user_global_anonymization g
CROSS JOIN community c
WHERE (g.anonymized OR g.hide_location)
  AND NOT EXISTS (
      SELECT 1 FROM website.user_anonymization ua
      WHERE ua.user_id = g.user_id AND ua.community_id = c.community_id
  );

CREATE OR REPLACE FUNCTION website.is_player_anonymized(p_player_id TEXT, p_community_id UUID)
RETURNS BOOLEAN AS $$
    SELECT EXISTS (
        SELECT 1
        FROM player p
        JOIN website.effective_user_anonymization ua
          ON ua.user_id::TEXT = COALESCE(p.associated_player_id, p.player_id)
         AND ua.community_id = p_community_id
        WHERE p.player_id = p_player_id AND ua.anonymized
    )
$$ LANGUAGE sql STABLE;

CREATE OR REPLACE FUNCTION website.is_player_anonymized_on_server(p_player_id TEXT, p_server_id TEXT)
RETURNS BOOLEAN AS $$
    SELECT website.is_player_anonymized(p_player_id, s.community_id)
    FROM server s WHERE s.server_id = p_server_id
$$ LANGUAGE sql STABLE;

CREATE OR REPLACE FUNCTION website.is_player_anonymized_anywhere(p_player_id TEXT)
RETURNS BOOLEAN AS $$
    SELECT EXISTS (
        SELECT 1
        FROM player p
        JOIN website.effective_user_anonymization ua
          ON ua.user_id::TEXT = COALESCE(p.associated_player_id, p.player_id)
        WHERE p.player_id = p_player_id AND ua.anonymized
    )
$$ LANGUAGE sql STABLE;

CREATE OR REPLACE FUNCTION website.is_superuser(check_user_id BIGINT)
RETURNS BOOLEAN AS $$
BEGIN
RETURN EXISTS (
    SELECT 1 FROM website.user_roles
    WHERE user_id = check_user_id AND role = 'superuser'
);
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION website.is_map_manager(check_user_id BIGINT)
RETURNS BOOLEAN AS $$
BEGIN
RETURN EXISTS (
    SELECT 1 FROM website.user_roles
    WHERE user_id = check_user_id AND role = 'map_manager'
);
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION website.is_community_admin(check_user_id BIGINT, check_community_id UUID)
RETURNS BOOLEAN AS $$
BEGIN
RETURN EXISTS (
    SELECT 1 FROM website.user_roles
    WHERE user_id = check_user_id
      AND role = 'community_admin'
      AND community_id = check_community_id
);
END;
$$ LANGUAGE plpgsql;


CREATE TYPE data_vote_type_enum AS ENUM ('UpVote', 'DownVote');


CREATE TABLE website.report_map_music (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    music_id UUID NOT NULL REFERENCES map_music(id) ON DELETE CASCADE,
    user_id BIGINT NOT NULL REFERENCES website.steam_user(user_id) ON DELETE CASCADE,
    reason TEXT NOT NULL CHECK (reason IN ('video_unavailable', 'wrong_video')),
    details TEXT NOT NULL DEFAULT '',
    suggested_youtube_url TEXT,
    current_youtube_music TEXT,
    status VARCHAR(20) NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'resolved', 'dismissed')),
    resolved_by BIGINT REFERENCES website.steam_user(user_id) ON DELETE SET NULL,
    resolved_at TIMESTAMP WITH TIME ZONE,
    timestamp TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT unique_pending_music_report UNIQUE (music_id, user_id, status) DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX idx_report_map_music_status ON website.report_map_music(status);
CREATE INDEX idx_report_map_music_music_id ON website.report_map_music(music_id);
CREATE INDEX idx_report_map_music_user_id ON website.report_map_music(user_id);


CREATE TYPE notification_preference_type AS ENUM (
    'Announcements',
    'System',
    'Map_Specific'
);

CREATE TABLE website.push_subscriptions (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id BIGINT NOT NULL REFERENCES website.steam_user(user_id) ON DELETE CASCADE,
    endpoint TEXT NOT NULL,
    p256dh_key TEXT NOT NULL,
    auth_key TEXT NOT NULL,
    user_agent TEXT,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    last_used_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(user_id, endpoint)
);

CREATE INDEX idx_push_subscriptions_user ON website.push_subscriptions(user_id);
CREATE INDEX idx_push_subscriptions_endpoint ON website.push_subscriptions(endpoint);
CREATE INDEX idx_push_subscriptions_last_used ON website.push_subscriptions(last_used_at);

CREATE TABLE website.notification_preferences (
    user_id BIGINT PRIMARY KEY REFERENCES website.steam_user(user_id) ON DELETE CASCADE,
    announcements_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    system_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    map_specific_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    updated_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX idx_notification_preferences_user ON website.notification_preferences(user_id);

CREATE TABLE website.push_vapid_keys (
    id SERIAL PRIMARY KEY,
    public_key TEXT NOT NULL,
    private_key TEXT NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    is_active BOOLEAN NOT NULL DEFAULT TRUE
);

CREATE UNIQUE INDEX idx_push_vapid_active ON website.push_vapid_keys(is_active) WHERE is_active = TRUE;

CREATE TABLE website.push_notification_log (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id BIGINT REFERENCES website.steam_user(user_id) ON DELETE CASCADE,
    subscription_id UUID REFERENCES website.push_subscriptions(id) ON DELETE CASCADE,
    notification_type notification_preference_type NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    sent_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    success BOOLEAN NOT NULL,
    error_message TEXT,
    http_status INTEGER
);

CREATE INDEX idx_push_log_user ON website.push_notification_log(user_id);
CREATE INDEX idx_push_log_sent_at ON website.push_notification_log(sent_at);
CREATE INDEX idx_push_notification_log_subscription ON website.push_notification_log(subscription_id);

CREATE TABLE website.map_change_subscriptions (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id BIGINT NOT NULL REFERENCES website.steam_user(user_id) ON DELETE CASCADE,
    server_id VARCHAR(100) NOT NULL REFERENCES server(server_id) ON DELETE CASCADE,
    subscription_id UUID NOT NULL REFERENCES website.push_subscriptions(id) ON DELETE CASCADE,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    triggered BOOLEAN NOT NULL DEFAULT FALSE,
    triggered_at TIMESTAMP WITH TIME ZONE,
    UNIQUE(user_id, server_id, subscription_id)
);

CREATE INDEX idx_map_change_subs_active ON website.map_change_subscriptions(server_id, triggered) WHERE triggered = FALSE;
CREATE INDEX idx_map_change_subs_user ON website.map_change_subscriptions(user_id);

CREATE TABLE website.map_notify_subscriptions (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id BIGINT NOT NULL REFERENCES website.steam_user(user_id) ON DELETE CASCADE,
    map_name TEXT NOT NULL,
    server_id VARCHAR(100) DEFAULT NULL REFERENCES server(server_id) ON DELETE CASCADE,
    subscription_id UUID NOT NULL REFERENCES website.push_subscriptions(id) ON DELETE CASCADE,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    triggered BOOLEAN NOT NULL DEFAULT FALSE,
    triggered_at TIMESTAMP WITH TIME ZONE,
    UNIQUE(user_id, map_name, server_id, subscription_id)
);

CREATE INDEX idx_map_notify_map_server ON website.map_notify_subscriptions(map_name, server_id) WHERE triggered = FALSE;
CREATE INDEX idx_map_notify_user ON website.map_notify_subscriptions(user_id);


CREATE TABLE website.server_requests (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id BIGINT NOT NULL REFERENCES website.steam_user(user_id) ON DELETE CASCADE,
    community_name TEXT NOT NULL,
    icon_url TEXT,
    servers JSONB NOT NULL,
    game_type TEXT NOT NULL CHECK (game_type IN ('cs2', 'csgo', 'tf2')),
    elaboration TEXT,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'approved', 'rejected')),
    reviewed_by BIGINT REFERENCES website.steam_user(user_id) ON DELETE SET NULL,
    reviewed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX idx_server_requests_user_id ON website.server_requests(user_id);
CREATE INDEX idx_server_requests_status ON website.server_requests(status);

CREATE TABLE website.player_claiming (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    player_id VARCHAR(100) NOT NULL REFERENCES player(player_id) ON DELETE CASCADE,
    server_id VARCHAR(100) NOT NULL REFERENCES server(server_id) ON DELETE CASCADE,
    user_id BIGINT NOT NULL REFERENCES website.steam_user(user_id) ON DELETE CASCADE,
    note TEXT,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'approved', 'rejected')),
    reviewed_by BIGINT REFERENCES website.steam_user(user_id) ON DELETE SET NULL,
    reviewed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);


CREATE UNIQUE INDEX uniq_player_claiming_pending
    ON website.player_claiming(player_id, user_id) WHERE status = 'pending';
CREATE INDEX idx_player_claiming_status ON website.player_claiming(status);
CREATE INDEX idx_player_claiming_player_id ON website.player_claiming(player_id);
CREATE INDEX idx_player_claiming_user_id ON website.player_claiming(user_id);

CREATE TABLE website.player_merges (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    from_player_id VARCHAR(100) NOT NULL REFERENCES player(player_id) ON DELETE CASCADE,
    into_player_id VARCHAR(100) NOT NULL REFERENCES player(player_id) ON DELETE CASCADE,
    original_name TEXT NOT NULL,
    claim_id UUID REFERENCES website.player_claiming(id) ON DELETE SET NULL,
    merged_by BIGINT REFERENCES website.steam_user(user_id) ON DELETE SET NULL,
    merged_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    reverted_at TIMESTAMPTZ
);
CREATE UNIQUE INDEX uniq_player_merges_active
    ON website.player_merges(from_player_id) WHERE reverted_at IS NULL;
CREATE INDEX idx_player_merges_into ON website.player_merges(into_player_id);

CREATE TABLE website.player_merge_sessions (
    merge_id UUID NOT NULL REFERENCES website.player_merges(id) ON DELETE CASCADE,
    session_id UUID PRIMARY KEY REFERENCES player_server_session(session_id) ON DELETE CASCADE
);
CREATE INDEX idx_player_merge_sessions_merge ON website.player_merge_sessions(merge_id);



CREATE TABLE map_metadata(
    name VARCHAR(100) PRIMARY KEY,
    workshop_id BIGINT NOT NULL,
    image_url TEXT,
    creators TEXT,
    file_bytes BIGINT,
    is_tryhard BOOLEAN,
    is_casual BOOLEAN,
    has_lasers BOOLEAN,
    resolved_workshop_id BIGINT
);

CREATE TABLE map_image(
    map VARCHAR(100) NOT NULL,
    game VARCHAR(15) NOT NULL,
    image_url TEXT NOT NULL,
    updated_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (map, game)
);

CREATE TABLE server_player_counts (
    server_id VARCHAR(100),
    bucket_time TIMESTAMP WITH TIME ZONE,
    player_count INT NOT NULL,
    PRIMARY KEY (server_id, bucket_time)
);
CREATE INDEX CONCURRENTLY IF NOT EXISTS idx_server_bucket_time_count
    ON server_player_counts (server_id, bucket_time DESC) INCLUDE (player_count);

CREATE TABLE community_player_counts (
    community_id UUID NOT NULL REFERENCES community(community_id) ON DELETE CASCADE,
    time_type    VARCHAR(10) NOT NULL,          -- '10min' | '1hr' | '1day' (matches CommunityGraphTime Display)
    bucket_time  TIMESTAMP WITH TIME ZONE NOT NULL,
    player_count BIGINT NOT NULL,
    PRIMARY KEY (community_id, time_type, bucket_time)
);
CREATE INDEX idx_community_player_counts_desc
    ON community_player_counts (community_id, time_type, bucket_time DESC);

CREATE TABLE region_time (
    region_id SMALLSERIAL PRIMARY KEY,
    region_name VARCHAR(20) NOT NULL,
    start_time TIME WITH TIME ZONE NOT NULL,
    end_time TIME WITH TIME ZONE NOT NULL
);
CREATE TABLE match_data(
    time_id integer REFERENCES server_map_played(time_id) ON DELETE SET NULL,
    extend_count SMALLINT DEFAULT 0,
    zombie_score SMALLINT NOT NULL,
    human_score SMALLINT NOT NULL,
    occurred_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP,
    server_id VARCHAR(100) REFERENCES server(server_id) ON DELETE CASCADE,
    estimated_time_end TIMESTAMP WITH TIME ZONE,
    server_time_end TIMESTAMP WITH TIME ZONE
);
CREATE INDEX idx_match_data_time_server ON match_data (time_id, server_id, occurred_at);
CREATE TABLE day_night (
    zone VARCHAR(10),
    geometry geometry
);

CREATE OR REPLACE FUNCTION get_server_player_counts(server_id TEXT)
RETURNS TABLE (
    server_id TEXT,
    bucket_time TIMESTAMP WITH TIME ZONE,
    player_count INTEGER
) AS $$
WITH vars AS (
    SELECT
        date_trunc('minute', COALESCE((
            SELECT MAX(bucket_time) FROM server_player_counts
            WHERE server_player_counts.server_id = get_server_player_counts.server_id LIMIT 1
        ), (
            SELECT MIN(started_at) FROM player_server_session
            WHERE player_server_session.server_id = get_server_player_counts.server_id LIMIT 1
        ))) AS start_time,
        date_trunc('minute', now()) AS end_time
),
time_buckets AS (
    SELECT generate_series(
        (SELECT start_time FROM vars),
        (SELECT end_time FROM vars),
        '1 minute'::interval
    ) AS bucket_time
),
filtered_sessions AS (
    SELECT *
    FROM player_server_session pss
    WHERE pss.server_id = get_server_player_counts.server_id
      AND pss.started_at <= (SELECT end_time FROM vars)
      AND (pss.ended_at >= (SELECT start_time FROM vars) OR (
          pss.ended_at IS NULL AND (CURRENT_TIMESTAMP - pss.last_verified) < INTERVAL '20 minutes'
      ))
),
historical_counts AS (
    SELECT
        tb.bucket_time,
        ps.server_id,
        COUNT(DISTINCT ps.player_id) AS player_count
    FROM time_buckets tb
    LEFT JOIN filtered_sessions ps
        ON tb.bucket_time >= ps.started_at
        AND tb.bucket_time <= COALESCE(ps.ended_at - INTERVAL '3 minutes', tb.bucket_time)
    GROUP BY tb.bucket_time, ps.server_id
)
SELECT
    COALESCE(server_id, get_server_player_counts.server_id),
    bucket_time,
    LEAST(player_count, 64)
FROM historical_counts;
$$ LANGUAGE SQL STABLE;

CREATE OR REPLACE FUNCTION get_community_player_counts(p_community_id UUID, p_time_type TEXT, p_width INTERVAL)
RETURNS TABLE (
    community_id UUID,
    time_type TEXT,
    bucket_time TIMESTAMP WITH TIME ZONE,
    player_count BIGINT
) AS $$
WITH vars AS (
    SELECT
        COALESCE((
            SELECT MAX(c.bucket_time) - p_width FROM community_player_counts c
            WHERE c.community_id = p_community_id AND c.time_type = p_time_type
        ), (
            SELECT date_bin(p_width, MIN(pss.started_at), 'epoch'::timestamptz)
            FROM player_server_session pss
            JOIN server s ON s.server_id = pss.server_id
            WHERE s.community_id = p_community_id
        )) AS start_time,
        date_bin(p_width, now(), 'epoch'::timestamptz) - p_width AS end_time
),
buckets AS (
    SELECT gs AS bucket_time, gs + p_width AS bucket_end
    FROM generate_series(
        (SELECT start_time FROM vars),
        (SELECT end_time FROM vars),
        p_width
    ) AS gs
),
community_servers AS (
    SELECT s.server_id FROM server s WHERE s.community_id = p_community_id
)
SELECT
    p_community_id,
    p_time_type,
    b.bucket_time,
    COUNT(DISTINCT pss.player_id)::bigint
FROM buckets b
LEFT JOIN player_server_session pss
    ON pss.server_id IN (SELECT cs.server_id FROM community_servers cs)
   AND tstzrange(pss.started_at, pss.ended_at)
       && tstzrange(b.bucket_time, b.bucket_end)
GROUP BY b.bucket_time
$$ LANGUAGE SQL STABLE;


CREATE OR REPLACE FUNCTION notify_player_activity() RETURNS trigger AS $$
BEGIN
  PERFORM pg_notify('player_activity', row_to_json(NEW)::text);
RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER trigger_table_player_activity
    AFTER INSERT ON player_server_activity
    FOR EACH ROW EXECUTE FUNCTION notify_player_activity();

CREATE OR REPLACE FUNCTION notify_map_activity() RETURNS trigger AS $$
BEGIN
  PERFORM pg_notify('map_changed', row_to_json(NEW)::text);
RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER trigger_table_map_activity
    AFTER INSERT ON server_map_played
    FOR EACH ROW EXECUTE FUNCTION notify_map_activity();


CREATE OR REPLACE FUNCTION notify_map_update() RETURNS trigger AS $$
BEGIN
  PERFORM pg_notify('map_update', row_to_json(NEW)::text);
RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER trigger_table_map_update
    AFTER UPDATE ON server_map_played
    FOR EACH ROW EXECUTE FUNCTION notify_map_update();


CREATE OR REPLACE FUNCTION notify_infraction_new() RETURNS trigger AS $$
BEGIN
  PERFORM pg_notify('infraction_new', row_to_json(NEW)::text);
RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER trigger_table_infraction_new
    AFTER INSERT ON server_infractions
    FOR EACH ROW EXECUTE FUNCTION notify_infraction_new();

CREATE OR REPLACE FUNCTION notify_infraction_update() RETURNS trigger AS $$
BEGIN
  PERFORM pg_notify('infraction_update', row_to_json(NEW)::text);
RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER trigger_table_infraction_update
    AFTER UPDATE ON server_infractions
    FOR EACH ROW EXECUTE FUNCTION notify_infraction_update();

CREATE VIEW player_server_mapped AS
SELECT
    DISTINCT p.player_id,
    p.player_name,
    p.created_at,
    pss.started_at,
    p.location,
    pss.session_id,
    pss.server_id,
    p.location_code ->> 'country' AS location_country
        FROM player_server_session pss
        JOIN player p ON p.player_id = pss.player_id
        WHERE pss.ended_at IS NULL
        AND CURRENT_TIMESTAMP - pss.started_at < INTERVAL '1 DAY'
        AND p.location IS NOT NULL
        AND NOT EXISTS (
            SELECT 1 FROM website.effective_user_anonymization ua
            WHERE ua.user_id::TEXT = COALESCE(p.associated_player_id, p.player_id)
              AND (ua.hide_location OR ua.anonymized)
        );

CREATE MATERIALIZED VIEW player_server_timed AS
SELECT
    pss.session_id AS fid,
    p.player_id,
    p.player_name,
    p.created_at,
    pss.started_at,
    pss.ended_at,
    pss.server_id,
    pss.last_verified,
    p.location_code ->> 'country'::text AS location_country,
    p.location AS geometry
FROM player_server_session pss
    JOIN player p ON p.player_id::text = pss.player_id::text
WHERE p.location IS NOT NULL
  AND NOT EXISTS (
      SELECT 1 FROM website.effective_user_anonymization ua
      WHERE ua.user_id::TEXT = COALESCE(p.associated_player_id, p.player_id)
        AND (ua.hide_location OR ua.anonymized)
  );

CREATE INDEX player_server_session_mv_geometry_gist
    ON player_server_timed
    USING GIST (geometry);

CREATE MATERIALIZED VIEW server_player_names AS
    SELECT DISTINCT known.server_id, p.player_id, p.player_name,
       COALESCE(ua.anonymized, FALSE) AS is_anonymous
    FROM (
        SELECT server_id, player_id FROM player_server_session
        UNION
        SELECT server_id, player_id FROM website.player_external_playtime
    ) known
    JOIN player p ON p.player_id = known.player_id
    JOIN server s ON s.server_id = known.server_id
    LEFT JOIN website.effective_user_anonymization ua
        ON ua.user_id::TEXT = COALESCE(p.associated_player_id, p.player_id)
       AND ua.community_id = s.community_id;

CREATE UNIQUE INDEX idx_spn_server_player ON server_player_names(server_id, player_id);
CREATE INDEX idx_spn_name_trgm ON server_player_names USING gin (lower(player_name) gin_trgm_ops);

CREATE SCHEMA external_data;
CREATE TABLE external_data.gfl_csgo_players (
    steamid64 VARCHAR(19) PRIMARY KEY,
    points DOUBLE PRECISION DEFAULT 0,
    human_time BIGINT DEFAULT 0,
    zombie_time BIGINT DEFAULT 0,
    zombie_killed INTEGER DEFAULT 0,
    headshot INTEGER DEFAULT 0,
    infected_time INTEGER DEFAULT 0,
    item_usage INTEGER DEFAULT 0,
    boss_killed INTEGER DEFAULT 0,
    leader_count INTEGER DEFAULT 0,
    td_count INTEGER DEFAULT 0,
    personaname TEXT DEFAULT '',
    avatarURL VARCHAR(255) DEFAULT '',
    timestamp TIMESTAMP DEFAULT NULL,
    rank_total_playtime BIGINT,
    rank_zombie_time BIGINT,
    rank_points BIGINT,
    rank_human_time BIGINT,
    rank_zombie_killed BIGINT,
    rank_headshot BIGINT,
    rank_infected_time BIGINT,
    rank_item_usage BIGINT,
    rank_boss_killed BIGINT,
    rank_leader_count BIGINT,
    rank_td_count BIGINT
);

CREATE TABLE external_data.nide_players (
    user_id BIGINT PRIMARY KEY,
    steam_id TEXT NOT NULL,
    name TEXT NOT NULL,
    points INTEGER DEFAULT NULL,
    rank INTEGER DEFAULT NULL,
    kills_per_minute DOUBLE PRECISION DEFAULT NULL,
    kills_per_death DOUBLE PRECISION DEFAULT NULL,
    headshots_per_kill DOUBLE PRECISION DEFAULT NULL,
    shots_per_kill DOUBLE PRECISION DEFAULT NULL,
    weapon_accuracy DOUBLE PRECISION DEFAULT NULL,
    headshots INTEGER DEFAULT NULL,
    kills INTEGER DEFAULT NULL,
    deaths INTEGER DEFAULT NULL,
    country VARCHAR(100) DEFAULT NULL,
    country_code VARCHAR(10) DEFAULT NULL,
    longest_kill_streak INTEGER DEFAULT NULL,
    longest_death_streak INTEGER DEFAULT NULL,
    total_connection_time INTEGER DEFAULT NULL,
    updated_at TIMESTAMP WITH TIME ZONE DEFAULT NULL
);

CREATE TABLE external_data.cola_players (
    steamid64 VARCHAR(19) NOT NULL,
    name TEXT NOT NULL,
    avatar_url VARCHAR(255) DEFAULT NULL,
    first_seen TIMESTAMP WITH TIME ZONE NOT NULL,
    last_seen TIMESTAMP WITH TIME ZONE NOT NULL,
    updated_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (steamid64, name)
);
CREATE INDEX idx_cola_players_name ON external_data.cola_players(name);

-- names seen on rsscs2.kr/bans rows, links the rss server's a2s name-only players to their steam64
CREATE TABLE external_data.rss_players (
    steamid64 VARCHAR(19) NOT NULL,
    name TEXT NOT NULL,
    first_seen TIMESTAMP WITH TIME ZONE NOT NULL,
    last_seen TIMESTAMP WITH TIME ZONE NOT NULL,
    updated_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (steamid64, name)
);
CREATE INDEX idx_rss_players_name ON external_data.rss_players(name);

CREATE TABLE external_data.mapeadores_playtime (
    steamid64 VARCHAR(19) PRIMARY KEY,
    name TEXT NOT NULL,
    minutes INTEGER NOT NULL,
    position INTEGER NOT NULL,
    is_supporter BOOLEAN NOT NULL,
    fetched_at TIMESTAMP WITH TIME ZONE NOT NULL
);

-- stats.skial.com zombie escape playtime (seconds, all time across both ze servers). na_share is the NA server's
-- share of the player's last 30 days, the rest goes to EU.
CREATE TABLE external_data.skial_ze_playtime (
    steamid64 VARCHAR(19) PRIMARY KEY,
    name TEXT NOT NULL,
    playtime INTEGER NOT NULL,
    afk_time INTEGER NOT NULL,
    season_playtime INTEGER NOT NULL,
    na_share REAL NOT NULL DEFAULT 1,
    last_seen TIMESTAMP WITH TIME ZONE,
    fetched_at TIMESTAMP WITH TIME ZONE NOT NULL
);

-- names skial's stats rankings and bans/comms have shown for a steam64, resolves a2s names on their servers.
CREATE TABLE external_data.skial_players (
    steamid64 VARCHAR(19) NOT NULL,
    name TEXT NOT NULL,
    last_seen TIMESTAMP WITH TIME ZONE NOT NULL,
    PRIMARY KEY (steamid64, name)
);
CREATE INDEX idx_skial_players_name ON external_data.skial_players(name);

-- names bans.otaku.tf has shown for a steam64, resolves a2s names on otaku's ze server.
CREATE TABLE external_data.otaku_players (
    steamid64 VARCHAR(19) NOT NULL,
    name TEXT NOT NULL,
    last_seen TIMESTAMP WITH TIME ZONE NOT NULL,
    PRIMARY KEY (steamid64, name)
);
CREATE INDEX idx_otaku_players_name ON external_data.otaku_players(name);

-- runawaytr.com profile header, points from their non-ze modes. points is the best server, total_points all of them.
CREATE TABLE external_data.runaway_points (
    steamid64 VARCHAR(19) PRIMARY KEY,
    points INTEGER NOT NULL,
    total_points INTEGER NOT NULL,
    fetched_at TIMESTAMP WITH TIME ZONE NOT NULL
);

CREATE TABLE external_data.player_stat_history (
    source TEXT NOT NULL,
    source_id TEXT NOT NULL,
    player_id VARCHAR(100) NOT NULL,
    recorded_at TIMESTAMP WITH TIME ZONE NOT NULL,
    stats JSONB NOT NULL,
    PRIMARY KEY (source, source_id, recorded_at)
);

-- trigger args: source, id column, steam64 column, fetched at column, then the stat columns to keep
CREATE OR REPLACE FUNCTION external_data.record_player_stats() RETURNS trigger AS $$
DECLARE
    fetched JSONB := to_jsonb(NEW);
    fetched_at TIMESTAMPTZ := (fetched ->> TG_ARGV[3])::TIMESTAMPTZ;
    kept JSONB;
BEGIN
    IF fetched_at IS NULL THEN
        RETURN NULL;
    END IF;

    SELECT jsonb_object_agg(stat, fetched -> stat) INTO kept FROM unnest(TG_ARGV[4:]) AS stat;

    UPDATE external_data.player_stat_history h
    SET player_id = fetched ->> TG_ARGV[2], stats = kept
    WHERE h.source = TG_ARGV[0] AND h.source_id = fetched ->> TG_ARGV[1]
      AND h.recorded_at > fetched_at - INTERVAL '1 day'
      AND h.recorded_at = (
          SELECT MAX(l.recorded_at) FROM external_data.player_stat_history l
          WHERE l.source = h.source AND l.source_id = h.source_id
      );

    IF NOT FOUND THEN
        INSERT INTO external_data.player_stat_history(source, source_id, player_id, recorded_at, stats)
        VALUES (TG_ARGV[0], fetched ->> TG_ARGV[1], fetched ->> TG_ARGV[2], fetched_at, kept);
    END IF;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER trigger_nide_stat_history_insert
AFTER INSERT ON external_data.nide_players
FOR EACH ROW EXECUTE FUNCTION external_data.record_player_stats(
    'nide', 'user_id', 'steam_id', 'updated_at',
    'points', 'rank', 'kills', 'deaths', 'headshots', 'shots_per_kill', 'weapon_accuracy',
    'longest_kill_streak', 'longest_death_streak', 'total_connection_time'
);

CREATE TRIGGER trigger_nide_stat_history_update
AFTER UPDATE ON external_data.nide_players
FOR EACH ROW WHEN (
    (OLD.points, OLD.kills, OLD.deaths, OLD.headshots, OLD.total_connection_time)
    IS DISTINCT FROM (NEW.points, NEW.kills, NEW.deaths, NEW.headshots, NEW.total_connection_time)
)
EXECUTE FUNCTION external_data.record_player_stats(
    'nide', 'user_id', 'steam_id', 'updated_at',
    'points', 'rank', 'kills', 'deaths', 'headshots', 'shots_per_kill', 'weapon_accuracy',
    'longest_kill_streak', 'longest_death_streak', 'total_connection_time'
);

CREATE TRIGGER trigger_mapeadores_stat_history_insert
AFTER INSERT ON external_data.mapeadores_playtime
FOR EACH ROW EXECUTE FUNCTION external_data.record_player_stats(
    'mapeadores', 'steamid64', 'steamid64', 'fetched_at', 'minutes', 'position'
);

CREATE TRIGGER trigger_mapeadores_stat_history_update
AFTER UPDATE ON external_data.mapeadores_playtime
FOR EACH ROW WHEN (OLD.minutes IS DISTINCT FROM NEW.minutes)
EXECUTE FUNCTION external_data.record_player_stats(
    'mapeadores', 'steamid64', 'steamid64', 'fetched_at', 'minutes', 'position'
);

CREATE TRIGGER trigger_skial_stat_history_insert
AFTER INSERT ON external_data.skial_ze_playtime
FOR EACH ROW EXECUTE FUNCTION external_data.record_player_stats(
    'skial', 'steamid64', 'steamid64', 'fetched_at', 'playtime', 'afk_time', 'na_share'
);

CREATE TRIGGER trigger_skial_stat_history_update
AFTER UPDATE ON external_data.skial_ze_playtime
FOR EACH ROW WHEN ((OLD.playtime, OLD.afk_time) IS DISTINCT FROM (NEW.playtime, NEW.afk_time))
EXECUTE FUNCTION external_data.record_player_stats(
    'skial', 'steamid64', 'steamid64', 'fetched_at', 'playtime', 'afk_time', 'na_share'
);

CREATE TRIGGER trigger_runaway_stat_history_insert
AFTER INSERT ON external_data.runaway_points
FOR EACH ROW EXECUTE FUNCTION external_data.record_player_stats(
    'runaway', 'steamid64', 'steamid64', 'fetched_at', 'points', 'total_points'
);

CREATE TRIGGER trigger_runaway_stat_history_update
AFTER UPDATE ON external_data.runaway_points
FOR EACH ROW WHEN ((OLD.points, OLD.total_points) IS DISTINCT FROM (NEW.points, NEW.total_points))
EXECUTE FUNCTION external_data.record_player_stats(
    'runaway', 'steamid64', 'steamid64', 'fetched_at', 'points', 'total_points'
);

CREATE OR REPLACE FUNCTION website.apply_external_playtime(
    p_player_id VARCHAR,
    p_server_id VARCHAR,
    p_source TEXT,
    p_external_total INTERVAL,
    p_fetched_at TIMESTAMP WITH TIME ZONE
) RETURNS void AS $$
DECLARE
    correction INTERVAL;
    tracked INTERVAL;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM player WHERE player_id = p_player_id)
       OR NOT EXISTS (SELECT 1 FROM server WHERE server_id = p_server_id) THEN
        RETURN;
    END IF;

    correction := p_external_total - COALESCE((
        SELECT SUM(LEAST(COALESCE(pss.ended_at, pss.last_verified, p_fetched_at), p_fetched_at) - pss.started_at)
        FROM player_server_session pss
        JOIN player p ON p.player_id = pss.player_id
        WHERE (p.player_id = p_player_id OR p.associated_player_id = p_player_id)
          AND pss.server_id = p_server_id
          AND pss.started_at < p_fetched_at
    ), INTERVAL '0');

    INSERT INTO website.player_external_playtime(
        player_id, server_id, source, external_total, fetched_at, playtime_correction
    )
    VALUES (p_player_id, p_server_id, p_source, p_external_total, p_fetched_at, correction)
    ON CONFLICT (player_id, server_id) DO UPDATE
    SET source = EXCLUDED.source,
        external_total = EXCLUDED.external_total,
        fetched_at = EXCLUDED.fetched_at,
        playtime_correction = EXCLUDED.playtime_correction
    WHERE website.player_external_playtime.fetched_at <= EXCLUDED.fetched_at;

    IF NOT FOUND THEN
        RETURN;
    END IF;

    tracked := COALESCE((
        SELECT SUM(pmt.total_playtime)
        FROM website.player_map_time pmt
        WHERE pmt.player_id = p_player_id AND pmt.server_id = p_server_id
    ), INTERVAL '0');

    INSERT INTO website.player_playtime(player_id, server_id, total_playtime, tracked_playtime, playtime_correction)
    VALUES (p_player_id, p_server_id, GREATEST(tracked + correction, INTERVAL '0'), tracked, correction)
    ON CONFLICT (player_id, server_id) DO UPDATE
    SET playtime_correction = EXCLUDED.playtime_correction,
        total_playtime = GREATEST(website.player_playtime.tracked_playtime + EXCLUDED.playtime_correction, INTERVAL '0');
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION website.apply_nide_external_playtime() RETURNS trigger AS $$
BEGIN
    IF NEW.total_connection_time IS NOT NULL AND NEW.updated_at IS NOT NULL THEN
        PERFORM website.apply_external_playtime(
            NEW.steam_id, '7ae2ca188ebf8be21d4f42b2827153ac', 'nide',
            make_interval(secs => NEW.total_connection_time), NEW.updated_at
        );
    END IF;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER trigger_nide_external_playtime_insert
AFTER INSERT ON external_data.nide_players
FOR EACH ROW EXECUTE FUNCTION website.apply_nide_external_playtime();

CREATE TRIGGER trigger_nide_external_playtime_update
AFTER UPDATE OF total_connection_time ON external_data.nide_players
FOR EACH ROW WHEN (OLD.total_connection_time IS DISTINCT FROM NEW.total_connection_time)
EXECUTE FUNCTION website.apply_nide_external_playtime();

CREATE OR REPLACE FUNCTION website.apply_mapeadores_external_playtime() RETURNS trigger AS $$
BEGIN
    PERFORM website.apply_external_playtime(
        NEW.steamid64, '674b592b744afc3c108d345a', 'mapeadores',
        make_interval(mins => NEW.minutes), NEW.fetched_at
    );
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER trigger_mapeadores_external_playtime_insert
AFTER INSERT ON external_data.mapeadores_playtime
FOR EACH ROW EXECUTE FUNCTION website.apply_mapeadores_external_playtime();

CREATE TRIGGER trigger_mapeadores_external_playtime_update
AFTER UPDATE OF minutes ON external_data.mapeadores_playtime
FOR EACH ROW WHEN (OLD.minutes IS DISTINCT FROM NEW.minutes)
EXECUTE FUNCTION website.apply_mapeadores_external_playtime();

CREATE OR REPLACE FUNCTION website.apply_skial_external_playtime() RETURNS trigger AS $$
BEGIN
    PERFORM website.apply_external_playtime(
        NEW.steamid64, '85568392920040258', 'skial',
        make_interval(secs => NEW.playtime * NEW.na_share), NEW.fetched_at
    );
    PERFORM website.apply_external_playtime(
        NEW.steamid64, '85568392920040216', 'skial',
        make_interval(secs => NEW.playtime * (1 - NEW.na_share)), NEW.fetched_at
    );
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER trigger_skial_external_playtime_insert
AFTER INSERT ON external_data.skial_ze_playtime
FOR EACH ROW EXECUTE FUNCTION website.apply_skial_external_playtime();

CREATE TRIGGER trigger_skial_external_playtime_update
AFTER UPDATE OF playtime, na_share ON external_data.skial_ze_playtime
FOR EACH ROW WHEN (OLD.playtime IS DISTINCT FROM NEW.playtime OR OLD.na_share IS DISTINCT FROM NEW.na_share)
EXECUTE FUNCTION website.apply_skial_external_playtime();

CREATE OR REPLACE FUNCTION website.reapply_linked_external_playtime() RETURNS trigger AS $$
BEGIN
    PERFORM website.apply_external_playtime(
        e.player_id, e.server_id, e.source, e.external_total, e.fetched_at
    )
    FROM website.player_external_playtime e
    WHERE e.player_id IN (OLD.associated_player_id, NEW.associated_player_id);
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER trigger_player_link_external_playtime
AFTER UPDATE OF associated_player_id ON player
FOR EACH ROW WHEN (OLD.associated_player_id IS DISTINCT FROM NEW.associated_player_id)
EXECUTE FUNCTION website.reapply_linked_external_playtime();

CREATE OR REPLACE FUNCTION website.backfill_external_playtime() RETURNS void AS $$
DECLARE
    gfl_tracking_since TIMESTAMP WITH TIME ZONE;
BEGIN
    PERFORM website.apply_external_playtime(
        n.steam_id, '7ae2ca188ebf8be21d4f42b2827153ac', 'nide',
        make_interval(secs => n.total_connection_time), n.updated_at
    )
    FROM external_data.nide_players n
    WHERE n.total_connection_time IS NOT NULL AND n.updated_at IS NOT NULL;

    PERFORM website.apply_external_playtime(
        m.steamid64, '674b592b744afc3c108d345a', 'mapeadores',
        make_interval(mins => m.minutes), m.fetched_at
    )
    FROM external_data.mapeadores_playtime m;

    PERFORM website.apply_external_playtime(
        k.steamid64, '85568392920040258', 'skial',
        make_interval(secs => k.playtime * k.na_share), k.fetched_at
    )
    FROM external_data.skial_ze_playtime k;

    PERFORM website.apply_external_playtime(
        k.steamid64, '85568392920040216', 'skial',
        make_interval(secs => k.playtime * (1 - k.na_share)), k.fetched_at
    )
    FROM external_data.skial_ze_playtime k;

    SELECT s.tracking_since INTO gfl_tracking_since FROM server s WHERE s.server_id = '85568392935951359';
    IF NOT FOUND THEN
        RETURN;
    END IF;

    INSERT INTO player(player_id, player_name, created_at)
    SELECT g.steamid64,
           COALESCE(NULLIF(g.personaname, ''), g.steamid64),
           COALESCE(g.timestamp AT TIME ZONE 'UTC', CURRENT_TIMESTAMP)
    FROM external_data.gfl_csgo_players g
    WHERE COALESCE(g.human_time, 0) + COALESCE(g.zombie_time, 0) > 0
    ON CONFLICT (player_id) DO NOTHING;

    PERFORM website.apply_external_playtime(
        g.steamid64, '85568392935951359', 'gfl',
        make_interval(secs => COALESCE(g.human_time, 0) + COALESCE(g.zombie_time, 0)),
        COALESCE(g.timestamp AT TIME ZONE 'UTC', gfl_tracking_since, CURRENT_TIMESTAMP)
    )
    FROM external_data.gfl_csgo_players g
    WHERE COALESCE(g.human_time, 0) + COALESCE(g.zombie_time, 0) > 0;
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION website.rank_gfl_csgo_players() RETURNS void AS $$
BEGIN
    UPDATE external_data.gfl_csgo_players g
    SET rank_total_playtime = r.rank_total_playtime,
        rank_zombie_time = r.rank_zombie_time,
        rank_points = r.rank_points,
        rank_human_time = r.rank_human_time,
        rank_zombie_killed = r.rank_zombie_killed,
        rank_headshot = r.rank_headshot,
        rank_infected_time = r.rank_infected_time,
        rank_item_usage = r.rank_item_usage,
        rank_boss_killed = r.rank_boss_killed,
        rank_leader_count = r.rank_leader_count,
        rank_td_count = r.rank_td_count
    FROM (
        SELECT
            steamid64,
            RANK() OVER (ORDER BY human_time + zombie_time DESC) AS rank_total_playtime,
            RANK() OVER (ORDER BY zombie_time DESC) AS rank_zombie_time,
            RANK() OVER (ORDER BY points DESC) AS rank_points,
            RANK() OVER (ORDER BY human_time DESC) AS rank_human_time,
            RANK() OVER (ORDER BY zombie_killed DESC) AS rank_zombie_killed,
            RANK() OVER (ORDER BY headshot DESC) AS rank_headshot,
            RANK() OVER (ORDER BY infected_time DESC) AS rank_infected_time,
            RANK() OVER (ORDER BY item_usage DESC) AS rank_item_usage,
            RANK() OVER (ORDER BY boss_killed DESC) AS rank_boss_killed,
            RANK() OVER (ORDER BY leader_count DESC) AS rank_leader_count,
            RANK() OVER (ORDER BY td_count DESC) AS rank_td_count
        FROM external_data.gfl_csgo_players
    ) r
    WHERE r.steamid64 = g.steamid64;
END;
$$ LANGUAGE plpgsql;

CREATE SCHEMA IF NOT EXISTS layers;
-- everything after this part, require PostGIS manual importing through QGIS


CREATE TABLE layers.countries_fixed (
    fid          BIGINT NOT NULL,
    geom         geometry(MultiPolygon,4326),
    featurecla   VARCHAR(15),
    scalerank    INTEGER,
    "LABELRANK"  INTEGER,
    "SOVEREIGNT" VARCHAR(32),
    "SOV_A3"     VARCHAR(3),
    "ADM0_DIF"   INTEGER,
    "LEVEL"      INTEGER,
    "TYPE"       VARCHAR(17),
    "TLC"        VARCHAR(1),
    "ADMIN"      VARCHAR(36),
    "ADM0_A3"    VARCHAR(3),
    "GEOU_DIF"   INTEGER,
    "GEOUNIT"    VARCHAR(36),
    "GU_A3"      VARCHAR(3),
    "SU_DIF"     INTEGER,
    "SUBUNIT"    VARCHAR(36),
    "SU_A3"      VARCHAR(3),
    "BRK_DIFF"   INTEGER,
    "NAME"       VARCHAR(29),
    "NAME_LONG"  VARCHAR(36),
    "BRK_A3"     VARCHAR(3),
    "BRK_NAME"   VARCHAR(32),
    "BRK_GROUP"  VARCHAR(17),
    "ABBREV"     VARCHAR(16),
    "POSTAL"     VARCHAR(4),
    "FORMAL_EN"  VARCHAR(52),
    "FORMAL_FR"  VARCHAR(35),
    "NAME_CIAWF" VARCHAR(45),
    "NOTE_ADM0"  VARCHAR(16),
    "NOTE_BRK"   VARCHAR(63),
    "NAME_SORT"  VARCHAR(36),
    "NAME_ALT"   VARCHAR(19),
    "MAPCOLOR7"  INTEGER,
    "MAPCOLOR8"  INTEGER,
    "MAPCOLOR9"  INTEGER,
    "MAPCOLOR13" INTEGER,
    "POP_EST"    DOUBLE PRECISION,
    "POP_RANK"   INTEGER,
    "POP_YEAR"   INTEGER,
    "GDP_MD"     INTEGER,
    "GDP_YEAR"   INTEGER,
    "ECONOMY"    VARCHAR(26),
    "INCOME_GRP" VARCHAR(23),
    "FIPS_10"    VARCHAR(3),
    "ISO_A2"     VARCHAR(5),
    "ISO_A2_EH"  VARCHAR(3),
    "ISO_A3"     VARCHAR(3),
    "ISO_A3_EH"  VARCHAR(3),
    "ISO_N3"     VARCHAR(3),
    "ISO_N3_EH"  VARCHAR(3),
    "UN_A3"      VARCHAR(4),
    "WB_A2"      VARCHAR(3),
    "WB_A3"      VARCHAR(3),
    "WOE_ID"     INTEGER,
    "WOE_ID_EH"  INTEGER,
    "WOE_NOTE"   VARCHAR(167),
    "ADM0_ISO"   VARCHAR(3),
    "ADM0_DIFF"  VARCHAR(1),
    "ADM0_TLC"   VARCHAR(3),
    "ADM0_A3_US" VARCHAR(3),
    "ADM0_A3_FR" VARCHAR(3),
    "ADM0_A3_RU" VARCHAR(3),
    "ADM0_A3_ES" VARCHAR(3),
    "ADM0_A3_CN" VARCHAR(3),
    "ADM0_A3_TW" VARCHAR(3),
    "ADM0_A3_IN" VARCHAR(3),
    "ADM0_A3_NP" VARCHAR(3),
    "ADM0_A3_PK" VARCHAR(3),
    "ADM0_A3_DE" VARCHAR(3),
    "ADM0_A3_GB" VARCHAR(3),
    "ADM0_A3_BR" VARCHAR(3),
    "ADM0_A3_IL" VARCHAR(3),
    "ADM0_A3_PS" VARCHAR(3),
    "ADM0_A3_SA" VARCHAR(3),
    "ADM0_A3_EG" VARCHAR(3),
    "ADM0_A3_MA" VARCHAR(3),
    "ADM0_A3_PT" VARCHAR(3),
    "ADM0_A3_AR" VARCHAR(3),
    "ADM0_A3_JP" VARCHAR(3),
    "ADM0_A3_KO" VARCHAR(3),
    "ADM0_A3_VN" VARCHAR(3),
    "ADM0_A3_TR" VARCHAR(3),
    "ADM0_A3_ID" VARCHAR(3),
    "ADM0_A3_PL" VARCHAR(3),
    "ADM0_A3_GR" VARCHAR(3),
    "ADM0_A3_IT" VARCHAR(3),
    "ADM0_A3_NL" VARCHAR(3),
    "ADM0_A3_SE" VARCHAR(3),
    "ADM0_A3_BD" VARCHAR(3),
    "ADM0_A3_UA" VARCHAR(3),
    "ADM0_A3_UN" INTEGER,
    "ADM0_A3_WB" INTEGER,
    "CONTINENT"  VARCHAR(23),
    "REGION_UN"  VARCHAR(10),
    "SUBREGION"  VARCHAR(25),
    "REGION_WB"  VARCHAR(26),
    "NAME_LEN"   INTEGER,
    "LONG_LEN"   INTEGER,
    "ABBREV_LEN" INTEGER,
    "TINY"       INTEGER,
    "HOMEPART"   INTEGER,
    "MIN_ZOOM"   DOUBLE PRECISION,
    "MIN_LABEL"  DOUBLE PRECISION,
    "MAX_LABEL"  DOUBLE PRECISION,
    "LABEL_X"    DOUBLE PRECISION,
    "LABEL_Y"    DOUBLE PRECISION,
    "NE_ID"      BIGINT,
    "WIKIDATAID" VARCHAR(8),
    "NAME_AR"    VARCHAR(72),
    "NAME_BN"    VARCHAR(148),
    "NAME_DE"    VARCHAR(46),
    "NAME_EN"    VARCHAR(44),
    "NAME_ES"    VARCHAR(44),
    "NAME_FA"    VARCHAR(66),
    "NAME_FR"    VARCHAR(54),
    "NAME_EL"    VARCHAR(86),
    "NAME_HE"    VARCHAR(78),
    "NAME_HI"    VARCHAR(126),
    "NAME_HU"    VARCHAR(52),
    "NAME_ID"    VARCHAR(46),
    "NAME_IT"    VARCHAR(48),
    "NAME_JA"    VARCHAR(63),
    "NAME_KO"    VARCHAR(47),
    "NAME_NL"    VARCHAR(49),
    "NAME_PL"    VARCHAR(47),
    "NAME_PT"    VARCHAR(43),
    "NAME_RU"    VARCHAR(86),
    "NAME_SV"    VARCHAR(57),
    "NAME_TR"    VARCHAR(42),
    "NAME_UK"    VARCHAR(91),
    "NAME_UR"    VARCHAR(67),
    "NAME_VI"    VARCHAR(56),
    "NAME_ZH"    VARCHAR(33),
    "NAME_ZHT"   VARCHAR(33),
    "FCLASS_ISO" VARCHAR(24),
    "TLC_DIFF"   VARCHAR(1),
    "FCLASS_TLC" VARCHAR(21),
    "FCLASS_US"  VARCHAR(30),
    "FCLASS_FR"  VARCHAR(18),
    "FCLASS_RU"  VARCHAR(14),
    "FCLASS_ES"  VARCHAR(18),
    "FCLASS_CN"  VARCHAR(24),
    "FCLASS_TW"  VARCHAR(15),
    "FCLASS_IN"  VARCHAR(14),
    "FCLASS_NP"  VARCHAR(24),
    "FCLASS_PK"  VARCHAR(15),
    "FCLASS_DE"  VARCHAR(18),
    "FCLASS_GB"  VARCHAR(18),
    "FCLASS_BR"  VARCHAR(12),
    "FCLASS_IL"  VARCHAR(15),
    "FCLASS_PS"  VARCHAR(15),
    "FCLASS_SA"  VARCHAR(15),
    "FCLASS_EG"  VARCHAR(24),
    "FCLASS_MA"  VARCHAR(24),
    "FCLASS_PT"  VARCHAR(18),
    "FCLASS_AR"  VARCHAR(12),
    "FCLASS_JP"  VARCHAR(18),
    "FCLASS_KO"  VARCHAR(18),
    "FCLASS_VN"  VARCHAR(12),
    "FCLASS_TR"  VARCHAR(18),
    "FCLASS_ID"  VARCHAR(24),
    "FCLASS_PL"  VARCHAR(18),
    "FCLASS_GR"  VARCHAR(18),
    "FCLASS_IT"  VARCHAR(18),
    "FCLASS_NL"  VARCHAR(18),
    "FCLASS_SE"  VARCHAR(18),
    "FCLASS_BD"  VARCHAR(24),
    "FCLASS_UA"  VARCHAR(18),

    PRIMARY KEY (fid)
);

CREATE VIEW countries_counted AS
SELECT
    c."NAME" as "name", COUNT(DISTINCT p.player_id) as player_count, c.geom as geometry
FROM layers.countries_fixed AS c
         LEFT JOIN player_server_mapped AS p
          ON c."ISO_A2_EH" = p.location_country OR
             ST_Within(p.location, c.geom)
GROUP BY
    c."NAME", c.geom;


--------------------------------------------------------------------------------------
-- everything after this part require pg_cron, ensure to install them


SELECT cron.schedule_in_database(
    'update-player-counts',
    '*/5 * * * *',  -- Every 5 minutes
    $$
        INSERT INTO server_player_counts (server_id, bucket_time, player_count)
        SELECT s.server_id, g.bucket_time, g.player_count
                       FROM server s
        JOIN LATERAL get_server_player_counts(s.server_id) AS g ON TRUE
        ON CONFLICT (server_id, bucket_time) DO UPDATE
        SET player_count = EXCLUDED.player_count;
    $$,
    'cs2_tracker_db'  -- INSERT YOUR DB NAME
);

SELECT cron.schedule_in_database(
    'cleanup-expired-refresh-tokens',
    '0 0 * * *',                        -- every day at midnight
    $$
        SELECT cleanup_expired_refresh_tokens();
    $$,
    'cs2_tracker_db' -- INSERT YOUR DB NAME
);

SELECT cron.schedule_in_database(
    'update-player-timed',
    '*/10 * * * *',  -- Every 10 minutes
    $$
        REFRESH MATERIALIZED VIEW player_server_timed;
    $$,
  'cs2_tracker_db'  -- INSERT YOUR DB NAME
);



SELECT cron.schedule_in_database(
    'update-server-player-names',
    '*/30 * * * *',  -- Every 30 minutes
    $$
        REFRESH MATERIALIZED VIEW CONCURRENTLY server_player_names;
    $$,
    'cs2_tracker_db'  -- INSERT YOUR DB NAME
);

SELECT cron.schedule_in_database(
    'update-player-map-rank',
    '0 0 * * *',
    $$
        REFRESH MATERIALIZED VIEW CONCURRENTLY website.player_map_rank;
    $$,
    'cs2_tracker_db'
);


SELECT cron.schedule_in_database(
    'update-player-play-rank',
    '0 0 * * *',  -- Every day
    $$
        REFRESH MATERIALIZED VIEW CONCURRENTLY website.player_playtime_ranks;
    $$,
    'cs2_tracker_db'  -- INSERT YOUR DB NAME
);

SELECT cron.schedule_in_database(
    'update-player-community-rank',
    '0 0 * * *',  -- Every day
    $$
        REFRESH MATERIALIZED VIEW CONCURRENTLY website.player_community_ranks;
    $$,
    'cs2_tracker_db'  -- INSERT YOUR DB NAME
);

SELECT cron.schedule_in_database(
    'update-player-global-map-rank',
    '0 0 * * *',  -- Every day
    $$
        REFRESH MATERIALIZED VIEW CONCURRENTLY website.player_global_map_rank;
    $$,
    'cs2_tracker_db'  -- INSERT YOUR DB NAME
);

SELECT cron.schedule_in_database(
    'update-global-playtime-rank',
    '10 0 * * *',  -- Every day
    $$
        WITH sums AS (
            SELECT COALESCE(p.associated_player_id, p.player_id) AS player_id,
                   SUM(pp.total_playtime) AS total_playtime,
                   SUM(pp.casual_playtime) AS casual_playtime,
                   SUM(pp.tryhard_playtime) AS tryhard_playtime,
                   SUM(pp.mixed_playtime) AS mixed_playtime,
                   SUM(pp.tracked_playtime) AS tracked_playtime,
                   COUNT(DISTINCT pp.server_id) AS server_count,
                   COUNT(DISTINCT s.community_id) AS community_count
            FROM website.player_playtime pp
            JOIN player p ON p.player_id = pp.player_id
            JOIN server s ON s.server_id = pp.server_id
            WHERE COALESCE(p.associated_player_id, p.player_id) ~ '^[0-9]+$'
            GROUP BY 1
        ),
        categorized AS (
            SELECT sums.*,
                CASE
                    WHEN tracked_playtime < INTERVAL '5 hours' THEN NULL
                    WHEN EXTRACT(EPOCH FROM casual_playtime) / NULLIF(EXTRACT(EPOCH FROM tracked_playtime), 0) >= 0.6 THEN 'casual'
                    WHEN EXTRACT(EPOCH FROM tryhard_playtime) / NULLIF(EXTRACT(EPOCH FROM tracked_playtime), 0) >= 0.6 THEN 'tryhard'
                    WHEN EXTRACT(EPOCH FROM mixed_playtime) / NULLIF(EXTRACT(EPOCH FROM tracked_playtime), 0) >= 0.6 THEN 'mixed'
                    ELSE NULL
                END AS category
            FROM sums
        ),
        ranked AS (
            SELECT categorized.*,
                   RANK() OVER (ORDER BY total_playtime DESC) AS global_rank,
                   RANK() OVER (ORDER BY casual_playtime DESC) AS casual_rank,
                   RANK() OVER (ORDER BY tryhard_playtime DESC) AS tryhard_rank
            FROM categorized
        )
        INSERT INTO website.player_global_playtime(
            player_id, total_playtime, casual_playtime, tryhard_playtime, category,
            server_count, community_count, global_rank, casual_rank, tryhard_rank,
            rank_calculated_at, synced_at
        )
        SELECT player_id, total_playtime, casual_playtime, tryhard_playtime, category,
               server_count, community_count, global_rank, casual_rank, tryhard_rank,
               CURRENT_TIMESTAMP, CURRENT_TIMESTAMP
        FROM ranked
        ON CONFLICT (player_id) DO UPDATE
        SET total_playtime = EXCLUDED.total_playtime,
            casual_playtime = EXCLUDED.casual_playtime,
            tryhard_playtime = EXCLUDED.tryhard_playtime,
            category = EXCLUDED.category,
            server_count = EXCLUDED.server_count,
            community_count = EXCLUDED.community_count,
            global_rank = EXCLUDED.global_rank,
            casual_rank = EXCLUDED.casual_rank,
            tryhard_rank = EXCLUDED.tryhard_rank,
            rank_calculated_at = EXCLUDED.rank_calculated_at,
            synced_at = EXCLUDED.synced_at;
    $$,
    'cs2_tracker_db'  -- INSERT YOUR DB NAME
);

SELECT cron.schedule_in_database(
    'cleanup-triggered-map-subscriptions',
    '0 2 * * *',  -- Run at 2 AM daily
    $$
        DELETE FROM website.map_change_subscriptions
        WHERE triggered = TRUE
          AND triggered_at < NOW() - INTERVAL '7 days';
    $$,
    'cs2_tracker_db'  -- INSERT YOUR DB NAME
);

SELECT cron.schedule_in_database(
    'update-community-counts-10min',
    '*/20 * * * *',  -- Every 20 minutes
    $$
        INSERT INTO community_player_counts (community_id, time_type, bucket_time, player_count)
        SELECT g.community_id, g.time_type, g.bucket_time, g.player_count
        FROM community c
        JOIN LATERAL get_community_player_counts(c.community_id, '10min', INTERVAL '10 minutes') AS g ON TRUE
        ON CONFLICT (community_id, time_type, bucket_time) DO UPDATE
        SET player_count = EXCLUDED.player_count;
    $$,
    'cs2_tracker_db'  -- INSERT YOUR DB NAME
);

SELECT cron.schedule_in_database(
    'update-community-counts-1hr',
    '0 */2 * * *',  -- Every 2 hours
    $$
        INSERT INTO community_player_counts (community_id, time_type, bucket_time, player_count)
        SELECT g.community_id, g.time_type, g.bucket_time, g.player_count
        FROM community c
        JOIN LATERAL get_community_player_counts(c.community_id, '1hr', INTERVAL '1 hour') AS g ON TRUE
        ON CONFLICT (community_id, time_type, bucket_time) DO UPDATE
        SET player_count = EXCLUDED.player_count;
    $$,
    'cs2_tracker_db'  -- INSERT YOUR DB NAME
);

SELECT cron.schedule_in_database(
    'update-community-counts-1day',
    '30 0 * * *',  -- Daily at 00:30 UTC, after the day bucket closes
    $$
        INSERT INTO community_player_counts (community_id, time_type, bucket_time, player_count)
        SELECT g.community_id, g.time_type, g.bucket_time, g.player_count
        FROM community c
        JOIN LATERAL get_community_player_counts(c.community_id, '1day', INTERVAL '1 day') AS g ON TRUE
        ON CONFLICT (community_id, time_type, bucket_time) DO UPDATE
        SET player_count = EXCLUDED.player_count;
    $$,
    'cs2_tracker_db'  -- INSERT YOUR DB NAME
);

