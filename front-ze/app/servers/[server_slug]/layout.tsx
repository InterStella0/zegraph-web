import getServerUser from "../../getServerUser";
import getBasicAnnouncements from "../../getBasicAnnouncements";
import getDiscordMembers from "../../getDiscordMembers";
import ServerDataProvider from "./ServerDataProvider";
import {ReactNode, Suspense} from "react";
import 'leaflet/dist/leaflet.css';
import ResponsiveAppSelector from "./ResponsiveAppSelector";
import Loading from "./loading.tsx";
import {getServerSlugOrNotFound} from "./util.ts";
import {getRecapServerIds} from "lib/recapServers";

export default async function ServerLayout({
    children,
    params,
}: {
    children: ReactNode;
    params: Promise<{ server_slug: string }>;
}) {
    const { server_slug } = await params
    const server = await getServerSlugOrNotFound(server_slug)
    const serverPromise = Promise.resolve(server)
    const hasRecapPromise = getRecapServerIds().then(ids => ids.includes(server.id))

    return <ServerDataProvider slugPromise={serverPromise}>
        <ResponsiveAppSelector serverPromise={serverPromise} user={getServerUser()} discordMembersPromise={getDiscordMembers()} announcementsPromise={getBasicAnnouncements()} hasRecapPromise={hasRecapPromise}>
            <Suspense fallback={<Loading />}>
                {children}
            </Suspense>
        </ResponsiveAppSelector>
    </ServerDataProvider>
}
