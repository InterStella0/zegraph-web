import {Server} from "types/community";
import {GAMES} from "utils/games";

export type RecapLabel = {
    /** What the recap calls the server: "GFL", or "GFL CS:GO" next to the community's CS2 server. */
    name: string,
    community: string,
    hasSiblings: boolean,
}

export function recapLabel(server: Server, communityServers: Server[], recapServerIds: string[]): RecapLabel {
    const community = server.community_shorten_name || server.community_name;
    const siblings = communityServers.filter(s => s.id !== server.id);
    const others = siblings.filter(s => recapServerIds.includes(s.id));
    const label = GAMES[server.game]?.label;
    const sameGame = others.some(s => s.game === server.game);
    const name = others.length === 0 || (server.game === "730_cs2" && !sameGame) ? community
        : label && !sameGame ? `${community} ${label}`
        : server.name;
    return { name, community, hasSiblings: siblings.length > 0 };
}
