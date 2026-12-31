import {HoverPrefetchLink} from "components/ui/HoverPrefetchLink";
import {cn} from "components/lib/utils";
import {RecapMap, ServerRecap} from "types/recap";
import {hourDecimals, maxOf, minutesPerSession, regionFacts, sharedMaps} from "utils/recap";
import {MapName} from "./MapName";
import {RankedList, RankedRow} from "./RankedList";
import {RecapCard, RecapSection} from "./RecapSection";
import {RecapMapImage} from "./RecapMapImage";
import {useRecapFormat} from "./useRecapFormat";

type SectionProps = { recap: ServerRecap, serverPath: string }

const REGION_TINTS: Record<string, string> = {
    "Asia + EU": 'var(--rc-pink)',
    "EU + NA": 'var(--rc-sand)',
    "NA + EU": 'var(--rc-mint)',
    "NA + Asia": 'var(--rc-sky)',
};

function useMapRows(serverPath: string) {
    const { num } = useRecapFormat();
    const rows = (maps: RecapMap[], pick: (map: RecapMap) => number, decimals: number[], max: number, after?: (map: string) => React.ReactNode): RankedRow[] =>
        maps.map((map, i) => ({
            key: map.map,
            label: <><MapName name={map.map} />{after?.(map.map)}</>,
            value: num(pick(map), decimals[i]),
            share: max > 0 ? pick(map) / max : 0,
            href: `${serverPath}/maps/${map.map}`,
        }));
    return {
        byHours: (maps: RecapMap[], max: number, after?: (map: string) => React.ReactNode) =>
            rows(maps, m => m.hours, hourDecimals(maps.map(m => m.hours)), max, after),
        byCount: (maps: RecapMap[], pick: (map: RecapMap) => number) =>
            rows(maps, pick, maps.map(() => 0), maxOf(maps.map(pick))),
    };
}

export function RecapMostPlayed({ recap, serverPath }: SectionProps) {
    const { t, hours } = useRecapFormat();
    const rest = recap.most_played.slice(1);
    if (rest.length === 0) return null;
    const decimals = hourDecimals(recap.most_played.map(m => m.hours)).slice(1);
    const tiles = rest.map((map, i) => ({ map, rank: i + 2, decimals: decimals[i] }));
    const split = rest.length > 5 ? 4 : rest.length;
    return <RecapSection title={t('restTitle')} description={t('restDescription', { last: recap.most_played.length })}>
        <div className="flex flex-col gap-7">
            {[tiles.slice(0, split), tiles.slice(split)].map((row, i) => row.length > 0 && (
                <ol key={i} start={row[0].rank} className={cn(
                    "grid grid-cols-2 gap-x-4 gap-y-6 @min-[700px]:grid-cols-4",
                    i === 1 && "@min-[700px]:grid-cols-3 @min-[880px]:grid-cols-5",
                )}>
                    {row.map(({ map, rank, decimals }) => (
                        <li key={map.map} className="recap-rise relative flex min-w-0 flex-col gap-2.5">
                            <div className="relative aspect-video overflow-hidden rounded-[10px]">
                                <RecapMapImage map={map.map} serverId={recap.server_id} size="medium" sizes="(max-width: 700px) 50vw, 320px" />
                            </div>
                            <div className="grid grid-cols-[auto_1fr] items-baseline gap-x-3">
                                <span className={cn("leading-none font-extrabold tracking-[-.04em]", i === 0 ? "text-[32px]" : "text-2xl")}>{rank}</span>
                                <div className="min-w-0">
                                    <HoverPrefetchLink href={`${serverPath}/maps/${map.map}`} className={cn("font-semibold after:absolute after:inset-0 after:rounded-[10px] hover:text-(--rc-hover) hover:underline", i === 0 ? "text-base" : "text-[15px]")}>
                                        <MapName name={map.map} />
                                    </HoverPrefetchLink>
                                    <div className="text-[15px] text-(--rc-muted)">{t('hours', hours(map.hours, decimals))}</div>
                                </div>
                            </div>
                        </li>
                    ))}
                </ol>
            ))}
        </div>
    </RecapSection>;
}

export function RecapTotals({ recap, serverPath }: SectionProps) {
    const { t, num } = useRecapFormat();
    const { byCount } = useMapRows(serverPath);
    const { most_player_hours: players, most_sessions: sessions, most_played: played } = recap;
    if (players.length === 0 || sessions.length === 0) return null;
    const shared = sharedMaps(players, sessions);
    const sameAsPlayed = sharedMaps(players, played);
    const title = shared === 0 ? t('overlapNone')
        : shared === players.length && shared === sessions.length ? t('overlapAll')
        : t('overlapSome', { count: shared });
    const description = sameAsPlayed === players.length
        ? t('playersSame', { count: players.length })
        : t('playersMostly', { shared: sameAsPlayed, count: players.length });
    const [most] = sessions;
    const minutes = minutesPerSession(most);
    return <RecapSection title={title} description={`${description} ${shared === 0 ? t('sessionsDifferent', { count: sessions.length }) : t('sessionsNeutral')}`}>
        <div className="grid gap-4 @min-[700px]:grid-cols-2 @min-[1010px]:grid-cols-3">
            <RecapCard>
                <h3 className="mb-3">{t('playerHours')}</h3>
                <RankedList rows={byCount(players, m => m.player_hours)} color="var(--rc-bar)" />
            </RecapCard>
            <RecapCard>
                <h3 className="mb-3">{t('listSessions')}</h3>
                <RankedList rows={byCount(sessions, m => m.sessions)} color="var(--rc-rose)" />
            </RecapCard>
            <div className="flex flex-col overflow-hidden rounded-[10px] bg-(--rc-panel) text-(--rc-panel-ink) @min-[700px]:col-span-2 @min-[1010px]:col-span-1">
                <div className="relative min-h-[220px] flex-[1_1_220px]">
                    <RecapMapImage map={most.map} serverId={recap.server_id} size="large" sizes="(max-width: 1010px) 100vw, 420px" alt={most.map} className="recap-calm" />
                </div>
                <div className="flex flex-col gap-2 p-6">
                    <p className="text-[72px]/none font-extrabold tracking-[-.05em]">{num(most.sessions)}</p>
                    <p className="text-lg/[1.45] wrap-anywhere">
                        {t('sessionsOf', { map: most.map, count: most.sessions })}
                        {minutes > 0 && ' ' + t('sessionLength', { count: minutes })}
                    </p>
                </div>
            </div>
        </div>
    </RecapSection>;
}

export function RecapTypes({ recap, serverPath }: SectionProps) {
    const { t } = useRecapFormat();
    const { byHours } = useMapRows(serverPath);
    const types = (['casual', 'tryhard', 'mixed', 'laser'] as const).map(type => ({ type, maps: recap.by_type[type] }));
    if (types.every(({ maps }) => maps.length === 0)) return null;
    const max = maxOf(types.flatMap(({ maps }) => maps.map(m => m.hours)));
    const unflagged = Math.round(recap.totals.unflagged_laser_share * 100);
    return <RecapSection title={t('typesTitle')} description={t('typesDescription')}>
        <div className="grid gap-4 @min-[640px]:grid-cols-2 @min-[1200px]:grid-cols-4">
            {types.map(({ type, maps }) => (
                <RecapCard key={type} className="px-5">
                    <h3 className="mb-3" style={{ color: `var(--rc-${type})` }}>{t(`type.${type}`)}</h3>
                    {maps.length > 0
                        ? <RankedList rows={byHours(maps, max)} color={`var(--rc-${type})`} className="text-sm" />
                        : <p className="text-[15px] text-(--rc-muted)">{t('noMaps')}</p>}
                </RecapCard>
            ))}
        </div>
        {unflagged >= 1 && <p className="max-w-[760px] text-[15px] text-(--rc-muted)">{t('laserNote', { percent: unflagged })}</p>}
    </RecapSection>;
}

export function RecapWindows({ recap, serverPath }: SectionProps) {
    const { t } = useRecapFormat();
    const { byHours } = useMapRows(serverPath);
    const { regions, only, winner, allWinnersDiffer, distinctive } = regionFacts(recap.by_region);
    if (regions.length === 0) return null;
    const max = maxOf(regions.flatMap(r => r.maps.map(m => m.hours)));
    const title = winner ? t(distinctive ? 'windowsSameSplit' : 'windowsSame') : t(allWinnersDiffer ? 'windowsAllDiffer' : 'windowsMixed');
    const total = distinctive?.region.maps.length;
    const description = [
        t('windowsDescription'),
        distinctive && t('windowsDot'),
        distinctive && t(distinctive.count * 2 === total ? 'windowsHalf' : 'windowsDistinctive', { count: distinctive.count, total, window: distinctive.region.name }),
    ].filter(Boolean).join(' ');
    return <RecapSection title={title} description={description}>
        <div className="grid gap-4 @min-[640px]:grid-cols-2 @min-[1200px]:grid-cols-4">
            {regions.map((region, i) => (
                <RecapCard key={region.name} className="overflow-hidden p-0">
                    <div className="px-5 pt-[18px] pb-4 text-(--rc-on-tint)" style={{ background: REGION_TINTS[region.name] ?? 'var(--rc-pink)' }}>
                        <h3>{region.name}</h3>
                        <p className="mt-0.5! text-[15px] tabular-nums">{t('windowTime', { start: region.start_utc, end: region.end_utc })}</p>
                    </div>
                    <RankedList
                        rows={byHours(region.maps, max, map => only[i].has(map) &&
                            <span role="img" aria-label={t('windowsOnly')} title={t('windowsOnly')} className="ml-[7px] inline-block size-2 rounded-full bg-(--rc-rose)" />)}
                        color="var(--rc-bar)"
                        className="px-5 pt-3 pb-5 text-sm"
                    />
                </RecapCard>
            ))}
        </div>
    </RecapSection>;
}
