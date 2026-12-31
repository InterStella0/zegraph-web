import {Metadata} from "next";
import {RecapCalculating} from "components/recap/RecapCalculating";
import {RecapPage} from "components/recap/RecapPage";
import type {ServerPageProps} from "../../page";
import {loadRecapPage} from "./getRecap";
import {recapMetadata} from "./recapMetadata";

export function generateMetadata({ params }: ServerPageProps): Promise<Metadata> {
    return recapMetadata(params, 'recapTitle', '/recap/2026');
}

export default async function Page({ params }: ServerPageProps) {
    const { server, recap, label, serverPath } = await loadRecapPage((await params).server_slug);
    if (!recap) return <RecapCalculating serverId={server.id} name={label.name} />;
    return <RecapPage recap={recap} label={label} serverPath={serverPath} />;
}
