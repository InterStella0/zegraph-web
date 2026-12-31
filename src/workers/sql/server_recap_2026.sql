WITH bounds AS (
    SELECT TIMESTAMPTZ '2026-01-01 00:00:00+00' AS year_start,
           TIMESTAMPTZ '2027-01-01 00:00:00+00' AS year_end
),
-- A map that "ran" for over 12 hours is an idle or crashed server, not play time.
all_plays AS MATERIALIZED (
    SELECT smp.time_id, smp.map,
           GREATEST(smp.started_at, b.year_start) AS started_at,
           LEAST(COALESCE(smp.ended_at, NOW()), b.year_end) AS ended_at
    FROM server_map_played smp
    CROSS JOIN bounds b
    WHERE smp.server_id = $1
      AND smp.started_at > b.year_start - INTERVAL '12 hours'
      AND smp.started_at < b.year_end
      AND COALESCE(smp.ended_at, NOW()) > GREATEST(smp.started_at, b.year_start)
      AND COALESCE(smp.ended_at, NOW()) - smp.started_at <= INTERVAL '12 hours'
      AND TRIM(smp.map) NOT IN ('', 'No Name')
),
-- Maps a server loads by itself when it restarts or empties. They stay in the totals but are not ranked.
default_maps AS (
    SELECT d.map
    FROM (VALUES
        ('65bdad6379cefd7ebcecce5c', 'ze_voodoo_islands_p'),
        ('674b592b744afc3c108d345a', 'ze_venice_escape_p'),
        ('85568392921267554', 'ze_lotr_minas_tiret_p'),
        ('85568392921267554', 'de_dust2'),
        ('85568392923137846', 'ze_random_v9'),
        ('85568392924650032', 'ze_random_v9'),
        ('85568392930302389', 'ze_greece_escape_p'),
        ('85568392931886775', 'ze_aztecnoob_p'),
        ('85568392931886775', 'ze_flying_world'),
        ('85568392931886775', 'de_dust2'),
        ('85568392934933797', 'ze_aztecnoob_p'),
        ('85568392934933797', 'de_mirage'),
        ('85568392935558257', 'ze_icecap_escape_p'),
        ('95659ee6bd', 'zm_fogtown_cs2')
    ) AS d(server_id, map)
    WHERE d.server_id = $1
),
tracked AS (
    SELECT MIN(pss.started_at) AS first_ever,
           MIN(pss.started_at) FILTER (WHERE pss.started_at >= b.year_start) AS first_in_year,
           MAX(pss.started_at) AS last_in_year
    FROM player_server_session pss
    CROSS JOIN bounds b
    WHERE pss.server_id = $1 AND pss.started_at < b.year_end
),
-- Linked accounts count as one player, and time on two of them at once counts once.
-- A player without a name left before finishing connecting.
spans AS MATERIALIZED (
    SELECT g.player_id, LOWER(span) AS started_at, UPPER(span) AS ended_at
    FROM (
        SELECT COALESCE(p.associated_player_id, p.player_id) AS player_id,
               RANGE_AGG(TSTZRANGE(
                   GREATEST(pss.started_at, b.year_start),
                   LEAST(COALESCE(pss.ended_at, pss.last_verified), b.year_end)
               )) AS online
        FROM player_server_session pss
        JOIN player p ON p.player_id = pss.player_id
        CROSS JOIN bounds b
        WHERE pss.server_id = $1
          AND pss.started_at > b.year_start - INTERVAL '2 days'
          AND pss.started_at < b.year_end
          AND COALESCE(pss.ended_at, pss.last_verified) > GREATEST(pss.started_at, b.year_start)
          AND TRIM(p.player_name) <> ''
          AND NOT EXISTS (
              SELECT 1 FROM bot_player bot
              WHERE bot.player_id IN (p.player_id, p.associated_player_id)
          )
        GROUP BY 1
    ) g
    CROSS JOIN LATERAL UNNEST(g.online) AS span
),
player_hours AS MATERIALIZED (
    SELECT player_id,
           SUM(EXTRACT(EPOCH FROM ended_at - started_at))::float8 / 3600 AS hours,
           MIN(started_at) AS first_seen
    FROM spans
    GROUP BY player_id
),
-- Split by hour so the two sides can hash join: an overlap join would compare every span to every play.
play_hours AS MATERIALIZED (
    SELECT pl.time_id, pl.map, h AS hour, GREATEST(pl.started_at, h) AS started_at,
           LEAST(pl.ended_at, h + INTERVAL '1 hour') AS ended_at
    FROM all_plays pl
    CROSS JOIN LATERAL GENERATE_SERIES(DATE_TRUNC('hour', pl.started_at, 'UTC'), pl.ended_at, INTERVAL '1 hour') AS h
),
span_hours AS MATERIALIZED (
    SELECT s.player_id, h AS hour, GREATEST(s.started_at, h) AS started_at,
           LEAST(s.ended_at, h + INTERVAL '1 hour') AS ended_at
    FROM spans s
    CROSS JOIN LATERAL GENERATE_SERIES(DATE_TRUNC('hour', s.started_at, 'UTC'), s.ended_at, INTERVAL '1 hour') AS h
),
player_map_hours AS MATERIALIZED (
    SELECT s.player_id, pl.map,
           SUM(EXTRACT(EPOCH FROM LEAST(s.ended_at, pl.ended_at) - GREATEST(s.started_at, pl.started_at)))::float8 / 3600 AS hours
    FROM span_hours s
    JOIN play_hours pl
      ON pl.hour = s.hour
     AND pl.started_at < s.ended_at
     AND pl.ended_at > s.started_at
    GROUP BY s.player_id, pl.map
),
-- An empty server cycling maps is not playing them.
plays AS MATERIALIZED (
    SELECT * FROM all_plays
    WHERE time_id IN (
        SELECT pl.time_id
        FROM play_hours pl
        JOIN span_hours s
          ON s.hour = pl.hour
         AND s.started_at < pl.ended_at
         AND s.ended_at > pl.started_at
    )
),
returning_players AS (
    SELECT DISTINCT COALESCE(p.associated_player_id, p.player_id) AS player_id
    FROM player_server_session pss
    JOIN player p ON p.player_id = pss.player_id
    CROSS JOIN bounds b
    WHERE pss.server_id = $1 AND pss.started_at < b.year_start
),
maps AS MATERIALIZED (
    SELECT p.map, p.hours, p.sessions,
           COALESCE(ph.player_hours, 0) AS player_hours,
           COALESCE(sm.is_casual, mm.is_casual, FALSE) AS is_casual,
           COALESCE(sm.is_tryhard, mm.is_tryhard, FALSE) AS is_tryhard,
           mm.has_lasers,
           COALESCE(cr.names, '{}') AS creators
    FROM (
        SELECT map, COUNT(*) AS sessions,
               SUM(EXTRACT(EPOCH FROM ended_at - started_at))::float8 / 3600 AS hours
        FROM plays
        GROUP BY map
    ) p
    LEFT JOIN (
        SELECT map, SUM(hours) AS player_hours FROM player_map_hours GROUP BY map
    ) ph ON ph.map = p.map
    LEFT JOIN server_map sm ON sm.server_id = $1 AND sm.map = p.map
    LEFT JOIN map_metadata mm ON mm.name = p.map
    -- An all-digit creator is a Steam account whose name was never resolved.
    LEFT JOIN LATERAL (
        SELECT ARRAY_AGG(DISTINCT TRIM(name)) AS names
        FROM REGEXP_SPLIT_TO_TABLE(mm.creators, ',') AS name
        WHERE TRIM(name) <> '' AND TRIM(name) !~ '^[0-9]+$'
    ) cr ON TRUE
),
map_rows AS MATERIALIZED (
    SELECT m.*,
           JSONB_BUILD_OBJECT(
               'map', m.map, 'hours', m.hours, 'player_hours', m.player_hours,
               'sessions', m.sessions, 'creators', TO_JSONB(m.creators)
           ) AS doc,
           ROW_NUMBER() OVER (ORDER BY m.hours DESC, m.map) AS hours_rank,
           ROW_NUMBER() OVER (ORDER BY m.player_hours DESC, m.map) AS player_hours_rank,
           ROW_NUMBER() OVER (ORDER BY m.sessions DESC, m.hours DESC, m.map) AS sessions_rank
    FROM maps m
    WHERE m.map NOT IN (SELECT map FROM default_maps)
      AND m.hours >= 0.05
),
-- With over a third of the hours on maps tagged neither casual nor tryhard, rankings by type mean nothing.
type_tags AS (
    SELECT COALESCE(SUM(hours) FILTER (WHERE is_casual OR is_tryhard) / NULLIF(SUM(hours), 0), 0) >= 2.0 / 3 AS usable
    FROM map_rows
),
map_types AS (
    SELECT t.kind, m.doc,
           ROW_NUMBER() OVER (PARTITION BY t.kind ORDER BY m.hours DESC, m.map) AS rank
    FROM map_rows m
    CROSS JOIN LATERAL (VALUES
        ('casual', m.is_casual AND NOT m.is_tryhard),
        ('tryhard', m.is_tryhard AND NOT m.is_casual),
        ('mixed', m.is_casual AND m.is_tryhard),
        ('laser', COALESCE(m.has_lasers, FALSE))
    ) AS t(kind, applies)
    WHERE t.applies AND (SELECT usable FROM type_tags)
),
regions AS (
    SELECT region_id, region_name, opens,
           closes - opens + INTERVAL '1 second'
               + CASE WHEN closes < opens THEN INTERVAL '1 day' ELSE INTERVAL '0' END AS length
    FROM (
        SELECT region_id, region_name,
               (start_time AT TIME ZONE 'UTC')::time AS opens,
               (end_time AT TIME ZONE 'UTC')::time AS closes
        FROM region_time
    ) r
),
region_maps AS (
    SELECT x.region_id, x.map, x.hours,
           ROW_NUMBER() OVER (PARTITION BY x.region_id ORDER BY x.hours DESC, x.map) AS rank
    FROM (
        SELECT r.region_id, pl.map,
               SUM(EXTRACT(EPOCH FROM LEAST(pl.ended_at, w.opens + r.length) - GREATEST(pl.started_at, w.opens)))::float8 / 3600 AS hours
        FROM plays pl
        CROSS JOIN regions r
        CROSS JOIN LATERAL GENERATE_SERIES(
            DATE_TRUNC('day', pl.started_at AT TIME ZONE 'UTC') - INTERVAL '1 day',
            DATE_TRUNC('day', pl.ended_at AT TIME ZONE 'UTC'),
            INTERVAL '1 day'
        ) AS day
        CROSS JOIN LATERAL (SELECT (day + r.opens) AT TIME ZONE 'UTC' AS opens) w
        WHERE w.opens < pl.ended_at AND w.opens + r.length > pl.started_at
          AND pl.map NOT IN (SELECT map FROM default_maps)
        GROUP BY r.region_id, pl.map
    ) x
    WHERE x.hours >= 0.05
),
creators AS (
    SELECT c.*, ROW_NUMBER() OVER (ORDER BY c.player_hours DESC, c.name) AS rank
    FROM (
        SELECT creator AS name, COUNT(*) AS maps, SUM(m.player_hours) AS player_hours,
               (ARRAY_AGG(m.map ORDER BY m.player_hours DESC, m.map))[1] AS top_map,
               MAX(m.player_hours) AS top_map_player_hours
        FROM maps m
        CROSS JOIN LATERAL UNNEST(m.creators) AS creator
        GROUP BY creator
    ) c
),
player_type_hours AS (
    SELECT pmh.player_id,
           COALESCE(SUM(pmh.hours) FILTER (WHERE m.is_casual AND NOT m.is_tryhard), 0) AS casual,
           COALESCE(SUM(pmh.hours) FILTER (WHERE m.is_tryhard AND NOT m.is_casual), 0) AS tryhard,
           COALESCE(SUM(pmh.hours) FILTER (WHERE m.is_casual AND m.is_tryhard), 0) AS mixed
    FROM player_map_hours pmh
    JOIN maps m ON m.map = pmh.map
    WHERE (SELECT usable FROM type_tags)
    GROUP BY pmh.player_id
),
player_lists AS (
    SELECT 'top' AS list, player_id, hours, NULL::timestamptz AS first_seen, NULL::text AS map FROM player_hours
    UNION ALL
    SELECT CASE WHEN m.is_casual THEN 'casual' ELSE 'tryhard' END, pmh.player_id, SUM(pmh.hours), NULL, NULL
    FROM player_map_hours pmh
    JOIN maps m ON m.map = pmh.map
    WHERE m.is_casual <> m.is_tryhard AND (SELECT usable FROM type_tags)
    GROUP BY 1, 2
    UNION ALL
    SELECT 'newcomers', ph.player_id, ph.hours, ph.first_seen, NULL
    FROM player_hours ph
    CROSS JOIN bounds b
    CROSS JOIN tracked t
    LEFT JOIN returning_players rp ON rp.player_id = ph.player_id
    WHERE t.first_ever < b.year_start AND rp.player_id IS NULL
    UNION ALL
    SELECT 'devoted', pmh.player_id, pmh.hours, NULL, NULL
    FROM player_map_hours pmh
    JOIN map_rows m ON m.map = pmh.map AND m.hours_rank = 1
    UNION ALL
    SELECT * FROM (
        SELECT DISTINCT ON (pmh.map) 'champions', pmh.player_id, pmh.hours, NULL::timestamptz, pmh.map
        FROM player_map_hours pmh
        JOIN map_rows m ON m.map = pmh.map AND m.hours_rank <= 10
        ORDER BY pmh.map, pmh.hours DESC, pmh.player_id
    ) champion
),
player_rows AS (
    SELECT r.list, r.rank,
           JSONB_STRIP_NULLS(JSONB_BUILD_OBJECT(
               'id', r.player_id, 'name', p.player_name, 'hours', r.hours,
               'first_seen', r.first_seen, 'map', r.map
           )) || CASE WHEN r.list = 'newcomers' THEN JSONB_BUILD_OBJECT(
               'casual_hours', COALESCE(pth.casual, 0),
               'tryhard_hours', COALESCE(pth.tryhard, 0),
               'mixed_hours', COALESCE(pth.mixed, 0)
           ) ELSE '{}' END AS doc
    FROM (
        SELECT pl.*, ROW_NUMBER() OVER (PARTITION BY pl.list ORDER BY pl.hours DESC, pl.player_id, pl.map) AS rank
        FROM player_lists pl
        WHERE pl.hours >= 0.05
    ) r
    JOIN player p ON p.player_id = r.player_id
    LEFT JOIN player_type_hours pth ON pth.player_id = r.player_id
    WHERE r.rank <= 10
),
player_docs AS (
    SELECT JSONB_OBJECT_AGG(list, docs) AS doc
    FROM (SELECT list, JSONB_AGG(doc ORDER BY rank) AS docs FROM player_rows GROUP BY list) l
),
type_docs AS (
    SELECT JSONB_OBJECT_AGG(kind, docs) AS doc
    FROM (SELECT kind, JSONB_AGG(doc ORDER BY rank) AS docs FROM map_types WHERE rank <= 10 GROUP BY kind) k
)
SELECT JSONB_BUILD_OBJECT(
    'year', 2026,
    'server_id', s.server_id,
    'server_name', COALESCE(s.server_name, s.server_id),
    'community_name', c.community_name,
    'game', smd.game,
    'generated_at', NOW(),
    'tracked_from', t.first_in_year,
    'tracked_until', t.last_in_year,
    'totals', (
        SELECT JSONB_BUILD_OBJECT(
            'player_hours', COALESCE(SUM(m.player_hours), 0),
            'map_sessions', COALESCE(SUM(m.sessions), 0)::bigint,
            'map_hours', COALESCE(SUM(m.hours), 0),
            'unique_players', (SELECT COUNT(*) FROM player_hours),
            'unique_maps', COUNT(*),
            'unflagged_laser_share', COALESCE(SUM(m.hours) FILTER (WHERE m.has_lasers IS NULL) / NULLIF(SUM(m.hours), 0), 0)
        )
        FROM maps m
    ),
    'most_played', (SELECT COALESCE(JSONB_AGG(doc ORDER BY hours_rank), '[]') FROM map_rows WHERE hours_rank <= 10),
    'most_player_hours', (SELECT COALESCE(JSONB_AGG(doc ORDER BY player_hours_rank), '[]') FROM map_rows WHERE player_hours_rank <= 10),
    'most_sessions', (SELECT COALESCE(JSONB_AGG(doc ORDER BY sessions_rank), '[]') FROM map_rows WHERE sessions_rank <= 10),
    'by_type', COALESCE((SELECT doc FROM type_docs), '{}'),
    'by_region', (
        SELECT COALESCE(JSONB_AGG(JSONB_BUILD_OBJECT(
            'name', r.region_name,
            'start_utc', TO_CHAR(r.opens, 'HH24:MI'),
            'end_utc', TO_CHAR(r.opens + r.length, 'HH24:MI'),
            'maps', (
                SELECT COALESCE(JSONB_AGG(m.doc || JSONB_BUILD_OBJECT('hours', rm.hours) ORDER BY rm.rank), '[]')
                FROM region_maps rm
                JOIN map_rows m ON m.map = rm.map
                WHERE rm.region_id = r.region_id AND rm.rank <= 10
            )
        ) ORDER BY r.region_id), '[]')
        FROM regions r
    ),
    'creators', (
        SELECT COALESCE(JSONB_AGG(JSONB_BUILD_OBJECT(
            'name', name, 'maps', maps, 'player_hours', player_hours,
            'top_map', top_map, 'top_map_player_hours', top_map_player_hours
        ) ORDER BY rank), '[]')
        FROM creators WHERE rank <= 10
    ),
    'players', COALESCE((SELECT doc FROM player_docs), '{}')
) AS "recap!: Json<ServerRecap>"
FROM server s
JOIN community c ON c.community_id = s.community_id
CROSS JOIN tracked t
LEFT JOIN server_metadata smd ON smd.server_id = s.server_id
WHERE s.server_id = $1
