import {ServerPlayerDetailedWithError} from "./page.tsx";
import {use} from "react";
import {notFound} from "next/navigation";
import {StillCalculate} from "utils/generalUtils.ts";
import PlayerCardDetail from "components/players/PlayerCardDetail.tsx";
import PlayerSessionTabs from "components/players/PlayerSessionTabs.tsx";
import PlayerTopMap from "components/players/PlayerTopMap.tsx";
import PlayerRegionPlayTime from "components/players/PlayerRegionPlayTime.tsx";
import PlayerInfractionRecord from "components/players/PlayerInfractionRecord.tsx";
import PlayerHourOfDay from "components/players/PlayerHourOfDay.tsx";
import PlayerMapPull from "components/players/PlayerMapPull.tsx";
import StillCalculatingPlayer from "./StillCalculatingPlayer.tsx";
import StalePlayerStats from "./StalePlayerStats.tsx";
import {PlayerStatSeedsProvider, PlayerStatsPatchProvider, PlayerStatSuspense} from "./PlayerStatsPatch.tsx";
import {PlayerPeriodProvider} from "./PlayerPeriod.tsx";
import PeriodSelector from "components/period/PeriodSelector.tsx";
import AccessDenied from "./AccessDenied.tsx";
import {SteamProfile} from "types/steam";

const STAT_CARDS = [
    ["col-span-12 md:col-span-6 xl:col-span-4", PlayerSessionTabs],
    ["col-span-12 md:col-span-6 xl:col-span-8", PlayerTopMap],
    ["col-span-12 md:col-span-6 xl:col-span-4", PlayerRegionPlayTime],
    ["col-span-12 md:col-span-6 xl:col-span-4", PlayerInfractionRecord],
    ["col-span-12 xl:col-span-8", PlayerHourOfDay],
    ["col-span-12", PlayerMapPull],
] as const;

export default function ResolvePlayerInformation({ serverPlayerPromise, userPromise, viewsPromise, statSeeds }: {
    serverPlayerPromise: Promise<ServerPlayerDetailedWithError>,
    userPromise: Promise<SteamProfile | null>,
    viewsPromise: Promise<number | null>,
    statSeeds: Record<string, Promise<unknown>>,
}) {
    const { player, server, error } = use(serverPlayerPromise)

    if (error?.code === 403) {
        return <AccessDenied />;
    }

    if (error?.code === 404) {
        notFound();
    }

    if (!player || player instanceof StillCalculate || !player.id) {
        return <StillCalculatingPlayer />;
    }

    return <PlayerStatsPatchProvider>
        <PlayerStatSeedsProvider promises={statSeeds}>
        <PlayerPeriodProvider serverId={server.id} playerId={player.id}>
            {/* Dense packing: on xl the card is 8 columns, and the first stat card fills the 4 beside it
                rather than the ad leaving that space empty. */}
            <div className="grid grid-cols-12 gap-4 grid-flow-row-dense">
                <div className="col-span-12">
                    <PeriodSelector />
                </div>
                {player.is_stale && <StalePlayerStats
                    serverId={server.id}
                    playerId={player.id}
                    calculatedAt={player.calculated_at}
                />}
                <div className="col-span-12 xl:col-span-8">
                    <PlayerCardDetail serverPlayerPromise={serverPlayerPromise} userPromise={userPromise} viewsPromise={viewsPromise} />
                </div>
                {STAT_CARDS.map(([span, Stat], index) => (
                    <div key={index} className={span}>
                        <PlayerStatSuspense>
                            <Stat serverPlayerPromise={serverPlayerPromise} />
                        </PlayerStatSuspense>
                    </div>
                ))}
            </div>
        </PlayerPeriodProvider>
        </PlayerStatSeedsProvider>
    </PlayerStatsPatchProvider>
}
