import {Metadata} from "next";
import {RecapCalculating} from "components/recap/RecapCalculating";
import {RecapStory} from "components/recap/story/RecapStory";
import type {ServerPageProps} from "../../../page";
import {loadRecapPage} from "../getRecap";
import {recapMetadata} from "../recapMetadata";

export function generateMetadata({ params }: ServerPageProps): Promise<Metadata> {
    return recapMetadata(params, 'recapStoryTitle', '/recap/2026/story');
}

export default async function Page({ params }: ServerPageProps) {
    const { server, recap, label, serverPath } = await loadRecapPage((await params).server_slug);
    if (!recap) return <RecapCalculating serverId={server.id} name={label.name} />;
    return <RecapStory recap={recap} name={label.name} recapPath={`${serverPath}/recap/2026`} />;
}
