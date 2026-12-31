import {unstable_cache} from "next/cache";
import {RecapServer} from "types/recap";
import {fetchUrl} from "utils/generalUtils";

const fetchRecapServerIds = unstable_cache(
    async () => {
        const servers: RecapServer[] = await fetchUrl('/recap/2026/servers', { signal: AbortSignal.timeout(3000) }, true, 0, 0, 1)
        return servers.map(server => server.server_id)
    },
    ['recap-2026-servers'],
    { revalidate: 300, tags: ['recap-2026-servers'] },
)

/** Servers with a 2026 recap; empty outside the week it is shown, or when the backend cannot say. */
export const getRecapServerIds = (): Promise<string[]> => fetchRecapServerIds().catch(() => [])
