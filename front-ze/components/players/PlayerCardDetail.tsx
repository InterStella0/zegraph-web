'use client'
import {useTranslations, useLocale} from 'next-intl';
import {ReactElement, use} from "react";
import {countryName, getFlagUrl, secondsToHours, StillCalculate} from "utils/generalUtils";
import { Card } from "components/ui/card";
import { Button } from "components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "components/ui/tooltip";
import { Badge } from "components/ui/badge";
import { PlayerAvatar } from "./PlayerAvatar";
import CategoryChip from "../ui/CategoryChip";
import { Bot } from "lucide-react";
import { cn } from "components/lib/utils";
import Link from "next/link";
import {useLocalDayjs} from "lib/hooks/useLocalDayjs";
import ErrorCatch from "../ui/ErrorMessage.tsx";
import { ServerPlayerDetailed} from "../../app/servers/[server_slug]/players/[player_id]/page";
import {DetailedPlayer} from "types/players";
import PlayerDetailHourBar from "./PlayerDetailHourBar";
import {Server} from "types/community";
import PlayerStats, {PlaytimeTotal} from "./PlayerStats";
import PlayerAliasesButton from "./PlayerAliasesButton";
import {BotBadge} from "./PlayerName";
import {PlayerInfo} from "../../app/servers/[server_slug]/players/[player_id]/util.ts";
import {SiSteam} from "@icons-pack/react-simple-icons";
import {usePatchedPlayer, usePlayerStat} from "../../app/servers/[server_slug]/players/[player_id]/PlayerStatsPatch";
import {usePeriod} from "components/period/Period";
import PlayerClaimButton from "./PlayerClaimButton";
import AssociatePlayerDialog from "./AssociatePlayerDialog";
import {SteamProfile} from "types/steam";
import ViewCount, {VIEWS_ABOVE} from "../ui/ViewCount";
import {censorText} from "utils/censor";

function AliasesDropdown({ aliases }) {
    const t = useTranslations('players.card');
    const primaryAlias = censorText(aliases[0]?.name) || '';
    const remainingCount = aliases.length - 1;

    return (
        <div className="relative">
            <div className="flex items-center gap-2 text-muted-foreground">
                <span className="text-sm overflow-hidden text-ellipsis whitespace-nowrap inline-block">
                    {primaryAlias}
                </span>

                {remainingCount > 0 && <>
                    <PlayerAliasesButton aliases={aliases} />
                    <span className="text-xs text-muted-foreground/60">
                        {t('moreAliases', {count: remainingCount})}
                    </span>
                </>}
            </div>
        </div>
    );
}

function RankChip({ label, rank, title = undefined }) {
    const tCommon = useTranslations('common');
    return (
        <Badge
            variant="outline"
            title={title}
            className="rounded-md bg-muted/40 px-2.5 py-1 text-xs font-medium whitespace-nowrap"
        >
            {label} {tCommon('ordinal', {n: rank})}
        </Badge>
    );
}

function GlobalProfileButton({ steamId, label, className }: { steamId: string, label: string, className?: string }) {
    return (
        <Button
            variant="ghost"
            size="sm"
            asChild
            className={cn(
                "border border-primary/40 bg-primary/15 px-3.5 text-foreground has-[>svg]:px-3.5 hover:bg-primary/25 hover:text-foreground dark:hover:bg-primary/25",
                className,
            )}
        >
            <Link href={`/players/${steamId}/profile`}>
                {label}
            </Link>
        </Button>
    );
}

function PlayerCardDetailDisplay({ server, player, user, viewsPromise }: {
    server: Server, player: PlayerInfo, user: SteamProfile | null, viewsPromise?: Promise<number | null>,
}): ReactElement {
    const t = useTranslations('players.card');
    const tCommon = useTranslations('common');
    const locale = useLocale();
    const toDayjs = useLocalDayjs();
    const { period } = usePeriod()
    const { data: periodStats } = usePlayerStat<DetailedPlayer>(server.id, player.id, 'detail', !!period)
    const stats = period ? periodStats : player
    const ranks = period ? null : player?.ranks
    const isOnline = !!player.online_since
    // The dot says online or offline, so the text is just how long they've been on, or when they left.
    const lastPlayedText = isOnline
        ? toDayjs(player.online_since).fromNow(true)
        : t('lastSession', {ago: toDayjs(player.last_played_ended).fromNow(), hours: secondsToHours(player.last_played_duration, locale)});
    const countryCode = player.country_code
    const steamId = !player.id.includes('-') ? player.id : player.associated_player_id || null
    const mapRank = ranks?.highest_map_rank
    const hasCategory = !!stats?.category && stats.category !== 'unknown'

    return (
        <div>
            <div className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 p-4 border-b border-border sm:grid-cols-[auto_minmax(0,1fr)_auto] sm:gap-x-6 sm:p-6">
                <div className="flex w-16 flex-col gap-3 sm:row-span-2 sm:w-[120px]">
                    <PlayerAvatar
                        uuid={player.id}
                        name={censorText(player.name)}
                        width={120}
                        height={120}
                        className="size-16! rounded-md sm:size-[120px]!"
                    />
                    {steamId && <GlobalProfileButton steamId={steamId} label={t('globalProfile')} className="hidden w-full sm:inline-flex" />}
                </div>

                <div className="flex min-w-0 items-start gap-2">
                    <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                            <h1 className="min-w-0 truncate text-xl font-semibold sm:text-2xl">
                                {censorText(player.name)}
                            </h1>
                            {player.is_bot && <BotBadge className="ml-0"/>}
                            {steamId && (
                                <Tooltip>
                                    <TooltipTrigger asChild>
                                        <Button variant="ghost" size="icon" className="size-7" asChild>
                                            <a href={`https://steamcommunity.com/profiles/${steamId}`} target="_blank" rel="noopener noreferrer">
                                                <SiSteam className="text-primary"/>
                                            </a>
                                        </Button>
                                    </TooltipTrigger>
                                    <TooltipContent>
                                        <p>{t('viewSteamProfile')}</p>
                                    </TooltipContent>
                                </Tooltip>
                            )}
                            <PlayerClaimButton
                                serverId={server.id}
                                playerId={player.id}
                                byId={server.byId}
                                associatedPlayerId={player.associated_player_id}
                                user={user}
                            />
                            {user?.is_superuser && !server.byId && (
                                <AssociatePlayerDialog
                                    serverId={server.id}
                                    playerId={player.id}
                                    playerName={player.name}
                                    associatedPlayerId={player.associated_player_id}
                                />
                            )}
                        </div>

                        {(countryCode || player.last_played) && <div className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-sm text-muted-foreground">
                            {countryCode && <span className="inline-flex items-center gap-2">
                                {/* eslint-disable-next-line @next/next/no-img-element */}
                                <img src={getFlagUrl(countryCode)} alt="" className="h-3.5 w-5 shrink-0 rounded-[2px] object-cover" />
                                {countryName(countryCode, locale)}
                            </span>}
                            {countryCode && player.last_played && <span aria-hidden className="text-muted-foreground/50">·</span>}
                            {player.last_played && <span
                                className={cn("inline-flex items-center gap-1.5", isOnline && "text-green-600 dark:text-green-500")}
                                suppressHydrationWarning
                            >
                                <span
                                    role="img"
                                    aria-label={isOnline ? tCommon('online') : tCommon('offline')}
                                    className={cn("size-2 shrink-0 rounded-full", isOnline ? "bg-green-500 animate-pulse" : "bg-muted-foreground/60")}
                                />
                                {lastPlayedText}
                            </span>}
                        </div>}
                        {player.is_bot && <p className="mt-1 flex items-center gap-1.5 text-sm text-amber-600 dark:text-amber-500">
                            <Bot className="size-4 shrink-0"/>
                            {t('botNotice')}
                        </p>}
                        <AliasesDropdown aliases={player.aliases} />
                    </div>
                    {steamId && <GlobalProfileButton steamId={steamId} label={t('globalShort')} className="sm:hidden" />}
                </div>

                <div className="col-span-2 mt-4 flex flex-wrap gap-2 empty:hidden sm:col-span-1 sm:col-start-2 sm:mt-3 sm:content-start">
                    {ranks && <RankChip label={t('ranked')} rank={ranks.server_playtime}/>}
                    {hasCategory && (
                        <CategoryChip category={stats.category} size="small" className="rounded-md px-2.5 py-1"/>
                    )}
                    {ranks?.global_playtime != null && <RankChip label={t('global')} rank={ranks.global_playtime} title={t('globalTitle')}/>}
                    {ranks && <>
                        <RankChip label={t('tryhard')} rank={ranks.tryhard_playtime}/>
                        <RankChip label={t('casual')} rank={ranks.casual_playtime}/>
                    </>}
                    {mapRank &&
                        <RankChip
                            label={`${mapRank.map} -`}
                            rank={mapRank.rank}
                            title={t('topOnMap', {rank: mapRank.rank, map: mapRank.map, hours: secondsToHours(mapRank.total_playtime, locale)})}/>
                    }
                </div>

                <div className="relative col-span-full mt-4 border-t pt-4 sm:col-span-1 sm:col-start-3 sm:row-span-2 sm:row-start-1 sm:mt-0 sm:border-0 sm:pt-0">
                    {/* Stacked under the rank chips on phones, so it shares the label's line there instead. */}
                    {viewsPromise && <ViewCount
                        viewsPromise={viewsPromise}
                        className={cn(VIEWS_ABOVE, "max-sm:static max-sm:float-right max-sm:mb-0")}
                        iconClassName="size-3"
                    />}
                    <PlaytimeTotal player={stats} />
                </div>

                <PlayerStats player={stats} className="col-span-full mt-4 sm:mt-6"/>
            </div>
            <PlayerDetailHourBar player={player} server={server} />
        </div>
    );
}

export default function PlayerCardDetail({ serverPlayerPromise, userPromise, viewsPromise }: {
    serverPlayerPromise: Promise<ServerPlayerDetailed>,
    userPromise: Promise<SteamProfile | null>,
    viewsPromise?: Promise<number | null>,
}) {
    const t = useTranslations('players.card');
    const {server, player } = usePatchedPlayer(serverPlayerPromise)
    const user = use(userPromise)
    if (player instanceof StillCalculate)
        return null

    return (
        <Card className="w-full">
            <ErrorCatch message={t('noDetail')}>
                <PlayerCardDetailDisplay server={server} player={player} user={user} viewsPromise={viewsPromise} />
            </ErrorCatch>
        </Card>
    )
}