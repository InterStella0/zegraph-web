import {cache} from "react";
import {recapLabel} from "components/recap/recapLabel";
import {getRecapServerIds} from "lib/recapServers";
import {Server} from "types/community";
import {ServerRecap} from "types/recap";
import {fetchApiServerUrl, orNotFound, StillCalculate} from "utils/generalUtils";
import {getCommunityData} from "../../../../getCommunity";
import {getServerSlugOrNotFound} from "../../util";

/** The server's recap, or null while the backend is still calculating it. */
export const getRecap = cache(async (serverId: string): Promise<ServerRecap | null> => {
    const recap = await orNotFound(fetchApiServerUrl(serverId, '/recap/2026', { cache: 'no-store' }, false));
    return recap instanceof StillCalculate ? null : recap;
});

export async function getRecapLabel(server: Server) {
    const [{ communities }, recapServerIds] = await Promise.all([getCommunityData(), getRecapServerIds()]);
    const community = communities.find(c => c.id === server.community_id);
    return recapLabel(server, community?.servers ?? [], recapServerIds);
}

export async function loadRecapPage(slug: string) {
    const server = await getServerSlugOrNotFound(slug);
    const [recap, label] = await Promise.all([getRecap(server.id), getRecapLabel(server)]);
    return { server, recap, label, serverPath: `/servers/${server.gotoLink}` };
}
