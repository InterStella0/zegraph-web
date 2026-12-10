import { DetailedPlayer, SteamProfileItems } from "./players";

export interface Server {
    id: string;
    name: string;
    players: number;
    max_players: number;
    status: boolean;
    fullIp: string;
    readable_link?: string | null;
    gotoLink: string;
    community_id: string;
    community_name: string;
    community_shorten_name: string;
    community_icon: string | null;
    website: string | null;
    discordLink: string | null;
    source: string | null;
    byId: boolean;
    map: string;
    game?: string | null;
    tracking_since: string | null;
}

export interface CommunityBase {
    id: string;
    name: string;
    shorten_name: string;
    icon_url?: string | null;
}

export interface Community extends CommunityBase {
    players: number;
    status: boolean;
    color: string;
    servers: Server[];
}

export interface ServerPlayerDetail {
    server_id: string;
    server_name: string;
    player: DetailedPlayer;
}

export interface CommunityPlayerDetail extends CommunityBase {
    servers: ServerPlayerDetail[];
}

export interface LinkedName {
    name: string;
    total_playtime: number;
    is_current: boolean;
}

export interface ProfileRecentSession {
    started_at: string;
    ended_at: string | null;
    duration: number;
}

export interface ProfileServerEntry {
    server_id: string;
    server_name: string;
    by_id: boolean;
    is_online: boolean;
    last_played: string | null;
    last_played_duration: number | null;
    player: DetailedPlayer;
    linked_names: LinkedName[];
    mergeable_count: number;
    recent_sessions: ProfileRecentSession[];
}

export interface CommunityPlaytimeRank {
    rank: number;
    total_players: number;
}

export interface ProfileCommunityDetail extends CommunityBase {
    rank: CommunityPlaytimeRank | null;
    servers: ProfileServerEntry[];
}

export interface PlayerMapRank {
    map: string;
    rank: number;
    total_players: number;
}

export interface GlobalMapRank {
    position: number;
    map: string;
    rank: number;
}

export interface GlobalPlaytimeSummary {
    total_playtime: number;
    casual_playtime: number;
    tryhard_playtime: number;
    category: string | null;
    rank: number | null;
    casual_rank: number | null;
    tryhard_rank: number | null;
    total_ranked_players: number;
    server_count: number;
    community_count: number;
    is_outdated: boolean;
    is_calculating: boolean;
    calculated_at: string | null;
    rank_calculated_at: string | null;
}

export interface ProfileSummary {
    total_playtime: number;
    community_count: number;
    server_count: number;
    is_online: boolean;
    last_online: string | null;
    last_session_duration: number | null;
    best_rank: GlobalMapRank | null;
    best_map_rank: PlayerMapRank | null;
    global: GlobalPlaytimeSummary;
    country_code: string | null;
}

export interface UserAnonymization {
    user_id: number;
    community_id?: string;
    anonymized: boolean;
    hide_location: boolean;
}

export interface GlobalAnonymization {
    user_id: string;
    anonymized: boolean;
    hide_location: boolean;
}

export interface ProfileResponse {
    steamid: string;
    name: string | null;
    summary: ProfileSummary;
    communities: ProfileCommunityDetail[];
    is_owner: boolean;
    can_manage_anonymization: boolean;
    anonymization: UserAnonymization[] | null;
    global_anonymization: GlobalAnonymization | null;
    steam_items: SteamProfileItems | null;
}

export interface CommunityHours {
    community_id: string;
    hours: number;
}

export interface GlobalPlayerSessionTime {
    bucket_time: string;
    hours: number;
    communities: CommunityHours[];
}

export interface CommunityLink {
    id: string;
    name: string;
    url: string;
    description: string | null;
    sort_order: number;
    created_at: string;
}

export interface SpecialThanks {
    id: string;
    display_name: string;
    description: string;
}
