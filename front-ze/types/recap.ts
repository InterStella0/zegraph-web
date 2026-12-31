// GET /servers/{server_id}/recap/2026
//   200 + data | code 202 "Calculating" (StillCalculate) | code 404 (server not eligible, or outside the window)
// GET /recap/2026/servers -> RecapServer[]   ([] outside the window)
// Every list is already sorted and at most 10 long. Any list can be empty or shorter than 10.
// All hours are floats. Dates are ISO-8601 UTC strings.

export interface RecapServer {
    server_id: string
    server_name: string
    community_name: string | null
    readable_link: string | null
}

export interface RecapMap {
    map: string
    hours: number          // hours the map was running
    player_hours: number   // everyone's time on it added up
    sessions: number       // times it was played
    creators: string[]     // [] when unknown
}

export interface RecapRegion {
    name: string           // "Asia + EU"
    start_utc: string      // "10:00"
    end_utc: string        // "16:00"
    maps: RecapMap[]       // `hours` is hours inside this window; player_hours and sessions are the map's year totals
}

export interface RecapCreator {
    name: string
    maps: number
    player_hours: number   // each co-creator is credited the map's full hours
    top_map: string
    top_map_player_hours: number
}

export interface RecapPlayer {
    id: string             // random when is_anonymous: do not link or fetch a picture
    name: string           // "Anonymous" when is_anonymous
    hours: number
    is_anonymous: boolean
    hidden_from_others: boolean // the viewer sees the real name, other people do not
}

export interface RecapNewcomer extends RecapPlayer {
    first_seen: string
    casual_hours: number   // on casual-only maps
    tryhard_hours: number  // on tryhard-only maps
    mixed_hours: number    // on maps marked both
}

export interface RecapChampion extends RecapPlayer {
    map: string
}

export interface ServerRecap {
    year: 2026
    server_id: string
    server_name: string
    community_name: string | null
    game: string | null        // "730_cs2" | "730_csgo" | "240" | "440", labels in GAME_META
    generated_at: string
    tracked_from: string       // first tracked session in 2026; later than 1 Jan for servers added mid-year
    tracked_until: string      // last tracked session in 2026
    totals: {
        player_hours: number
        map_sessions: number
        map_hours: number
        unique_players: number
        unique_maps: number
        unflagged_laser_share: number  // 0..1, share of map_hours on maps with no laser flag
    }
    most_played: RecapMap[]        // by hours
    most_player_hours: RecapMap[]  // by player_hours
    most_sessions: RecapMap[]      // by sessions
    by_type: {
        casual: RecapMap[]
        tryhard: RecapMap[]
        mixed: RecapMap[]
        laser: RecapMap[]
    }
    by_region: RecapRegion[]
    creators: RecapCreator[]
    players: {
        top: RecapPlayer[]
        casual: RecapPlayer[]      // hours on casual-only maps
        tryhard: RecapPlayer[]     // hours on tryhard-only maps
        newcomers: RecapNewcomer[] // [] when the server was first tracked in 2026 (nobody can be called new)
        devoted: RecapPlayer[]     // hours on most_played[0].map
        champions: RecapChampion[] // the top player of each most_played map, sorted by hours
    }
}
