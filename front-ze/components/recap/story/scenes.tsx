import {CSSProperties, ReactNode} from "react";
import Link from "next/link";
import {PlayerName} from "components/players/PlayerName";
import {cn} from "components/lib/utils";
import {RecapMap, RecapPlayer, ServerRecap} from "types/recap";
import {
    backToBack, creatorFacts, heroFacts, hourDecimals, hoursADay, minutesPerSession, placeIn, playerFacts, regionFacts, roundTotal, shareOf, shareOfYear,
} from "utils/recap";
import {MapName} from "../MapName";
import {bold} from "../RecapPeople";
import {RecapFace} from "../RecapFace";
import {RecapMapImage} from "../RecapMapImage";
import {RecapFormat} from "../useRecapFormat";

export type SceneId = 'total' | 'countdown' | 'topMap' | 'mostSessions' | 'windows' | 'creators'
    | 'playersIntro' | 'topPlayer' | 'devoted' | 'newcomer' | 'champions' | 'outro'

export type Scene = {
    id: SceneId,
    /** 0 stays until the viewer moves on. */
    seconds: number,
    background: string,
    ink: string,
    maps?: string[],
    content?: ReactNode,
    /** Shown above the tap areas, for scenes with their own buttons. */
    overlay?: ReactNode,
}

type SceneInput = {
    recap: ServerRecap,
    name: string,
    recapPath: string,
    format: RecapFormat,
    replay: () => void,
}

const INK = '#2a0528', PHOTO = '#14100f', PINK = '#ffc4ec', WHITE = '#ffffff';
const PAGE = { background: 'var(--rc-bg)', ink: 'var(--rc-ink)' };
const REGION_TINTS: Record<string, string> = { "Asia + EU": '#ffc4d8', "EU + NA": '#ffe3a8', "NA + EU": '#b9e6e3', "NA + Asia": '#bfddf8' };
const SHADOW = "[text-shadow:0_1px_5px_rgb(0_0_0/.85)]";

const delay = (seconds: number): CSSProperties => ({ animationDelay: `${seconds.toFixed(2)}s` });
const longestWord = (text: string) => Math.max(...text.split(/\s+/).map(word => [...word].length));

function Figures({ rows }: { rows: { label: string, value: string }[] }) {
    if (rows.length === 0) return null;
    return <dl className="flex min-w-0 flex-[1_1_300px] flex-col gap-[2.4cqh]">
        {rows.map(({ label, value }, i) => (
            <div key={label} className="story-side flex flex-col-reverse" style={delay(2.2 + i * 0.3)}>
                <dt className="text-[clamp(16px,2.6cqmin,24px)]/[1.3] font-medium">{label}</dt>
                <dd className="story-figure">{value}</dd>
            </div>
        ))}
    </dl>;
}

function Person({ player, lead, large, children, aside }: { player: RecapPlayer, lead: ReactNode, large?: boolean, children: ReactNode, aside: ReactNode }) {
    return <div className="story-scene story-people">
        <div className="flex min-w-0 flex-[1.35_1_300px] flex-col gap-[1.6cqh]">
            <h2 className="story-lead story-up wrap-anywhere" style={delay(0.4)}>{lead}</h2>
            <div className="story-pop flex items-center gap-[clamp(14px,2.6cqmin,26px)]" style={delay(1)}>
                <RecapFace player={player} className={large ? "story-face-large" : "story-face"} />
                <p className="story-person min-w-0 wrap-anywhere" style={{ '--word': longestWord(player.name) } as CSSProperties}>
                    <PlayerName name={player.name} isAnonymous={player.is_anonymous} />
                </p>
            </div>
            <p className="story-note story-up" style={delay(1.8)}>{children}</p>
        </div>
        {aside}
    </div>;
}

function MapPhoto({ map, serverId, className, style }: { map: string, serverId: string, className?: string, style?: CSSProperties }) {
    return <div className={cn("absolute inset-0", className)} style={style}>
        <RecapMapImage map={map} serverId={serverId} size="extra_large" sizes="100vw" />
    </div>;
}

function RollingNumber({ value, start, step, className }: { value: string, start: number, step: number, className: string }) {
    const chars = [...value];
    return <span role="img" aria-label={value} className={className} style={{ '--chars': Math.max(5, chars.length) } as CSSProperties}>
        {chars.map((char, i) => /\d/.test(char)
            ? <span key={i} className="story-digit">
                <span className="story-roll" style={{ transform: `translateY(${-(10 + Number(char))}em)`, ...delay(start + i * step) }}>
                    {'0\n1\n2\n3\n4\n5\n6\n7\n8\n9\n0\n1\n2\n3\n4\n5\n6\n7\n8\n9'}
                </span>
            </span>
            : <span key={i}>{char}</span>)}
    </span>;
}

function totalScene({ recap, name, format: { t, num } }: SceneInput): Scene {
    const total = num(roundTotal(recap.totals.player_hours));
    const length = backToBack(recap.totals.player_hours);
    return {
        id: 'total', seconds: 8, background: INK, ink: WHITE,
        content: <div className="story-scene" style={{ color: PINK }}>
            <h2 className="story-statement story-up text-white" style={delay(0.4)}>{t('story.spent', { name })}</h2>
            <RollingNumber value={total} start={0.5} step={0.14} className="story-digits" />
            <p className="story-statement story-up text-white" style={delay(1.4)}>{t('story.onServer')}</p>
            {length && <p className="story-text story-up" style={delay(3.4)}>
                {t(length.unit === 'years' ? 'story.backToBackYears' : 'story.backToBackDays', { count: length.count })}
            </p>}
        </div>,
    };
}

function countdownScene({ recap, name, format: { t, hours } }: SceneInput): Scene | null {
    const decimals = hourDecimals(recap.most_played.map(m => m.hours));
    const maps = recap.most_played.map((map, i) => ({ map, rank: i + 1, decimals: decimals[i] })).slice(1, 5).reverse();
    if (maps.length < 2) return null;
    return {
        id: 'countdown', seconds: 8, ...PAGE, maps: maps.map(m => m.map.map),
        content: <div className="story-scene">
            <h2 className="story-up" style={delay(0.3)}>{t('story.keptGoing', { name })}</h2>
            <ol reversed start={maps.length + 1} className="grid grid-cols-[repeat(auto-fit,minmax(150px,1fr))] gap-4">
                {maps.map(({ map, rank, decimals }, i) => (
                    <li key={map.map} className="story-pop flex min-w-0 flex-col gap-2" style={delay(1 + i)}>
                        <div className="relative aspect-[4/3] max-h-[24cqh] w-full overflow-hidden rounded-xl @min-[700px]:max-h-none">
                            <RecapMapImage map={map.map} serverId={recap.server_id} size="extra_large" sizes="(max-width: 700px) 50vw, 25vw" />
                        </div>
                        <span className="text-[clamp(34px,7cqmin,60px)]/none font-extrabold tracking-[-.05em]">{rank}</span>
                        <span className="text-base font-semibold">
                            <MapName name={map.map} /><br />
                            <span className="font-medium text-(--rc-muted)">{t('hours', hours(map.hours, decimals))}</span>
                        </span>
                    </li>
                ))}
            </ol>
        </div>,
    };
}

function topMapScene({ recap, format: { t, num, hours } }: SceneInput): Scene | null {
    const facts = heroFacts(recap);
    if (!facts) return null;
    const { top, days } = facts;
    const values = { hours: hours(top.hours).value, playerHours: num(top.player_hours) };
    return {
        id: 'topMap', seconds: 8, background: PHOTO, ink: WHITE, maps: [top.map],
        content: <>
            <MapPhoto map={top.map} serverId={recap.server_id} className="story-zoom" />
            <div aria-hidden className="absolute inset-0 bg-[linear-gradient(to_top,rgba(12,6,10,.95)_0%,rgba(12,6,10,.72)_42%,rgba(12,6,10,.1)_80%)]" />
            <div className="absolute inset-x-[6cqw] bottom-[7cqh] flex flex-col gap-[2.4cqh]">
                <p className="story-up text-[clamp(22px,4cqmin,40px)] font-bold" style={delay(0.5)}>{t('story.numberOne')}</p>
                <h2 className="story-map-name story-pop" style={{ '--chars': Math.min(20, top.map.length), ...delay(1.5) } as CSSProperties}><MapName name={top.map} /></h2>
                <p className="story-text story-up max-w-[34em]" style={delay(2.6)}>
                    {days >= 2 ? t('story.numberOneDays', { ...values, count: days }) : t('story.numberOneHours', values)}
                </p>
            </div>
        </>,
    };
}

function mostSessionsScene({ recap, format: { t, num } }: SceneInput): Scene | null {
    const [most] = recap.most_sessions;
    if (!most) return null;
    const count = `${num(most.sessions)}×`;
    const minutes = minutesPerSession(most);
    return {
        id: 'mostSessions', seconds: 6, background: PHOTO, ink: WHITE, maps: [most.map],
        content: <>
            <MapPhoto map={most.map} serverId={recap.server_id} className="story-zoom recap-calm" />
            <div aria-hidden className="absolute inset-0 bg-[linear-gradient(to_bottom,rgba(12,6,10,.72)_0%,rgba(12,6,10,.45)_45%,rgba(12,6,10,0)_80%)]" />
            <div className="absolute inset-x-[6cqw] top-[88px] flex flex-col gap-[1.6cqh]">
                <h2 className="story-statement story-up" style={delay(0.4)}>
                    {t(recap.most_played[0]?.map === most.map ? 'story.loadedMostToo' : 'story.loadedMost')}
                </h2>
                <p className="story-count story-pop" style={{ '--chars': count.length, ...delay(1) } as CSSProperties}>{count}</p>
            </div>
            <p className="story-text story-up absolute inset-x-0 bottom-0 px-[6cqw] pt-[3.4cqh] pb-[max(4.4cqh,env(safe-area-inset-bottom))] wrap-anywhere" style={{ background: INK, ...delay(2.2) }}>
                {minutes > 0 ? t.rich('story.minutesAtATime', { b: bold, map: most.map, count: minutes }) : <strong>{most.map}</strong>}
            </p>
        </>,
    };
}

function windowsScene({ recap, format: { t, hours } }: SceneInput): Scene | null {
    const { regions, winner, everySecond, distinctSeconds } = regionFacts(recap.by_region);
    if (regions.length < 2) return null;
    const runnersUp = winner !== null && everySecond;
    const place = runnersUp ? 1 : 0;
    const maps = regions.map(region => region.maps[place]);
    return {
        id: 'windows', seconds: 8, background: INK, ink: WHITE, maps: maps.map(m => m.map),
        content: <div className="absolute inset-0 flex flex-col overflow-hidden">
            <div className="flex flex-col gap-[1.4cqh] px-[6cqw] pt-[84px] pb-[3cqh]">
                <h2 className="story-up" style={delay(0.3)}>{t(runnersUp ? 'story.runnerUp' : 'story.whoWon')}</h2>
                <p className="story-note story-up wrap-anywhere" style={{ color: PINK, ...delay(0.6) }}>
                    {!runnersUp ? t('story.whoWonDescription')
                        : t(distinctSeconds > regions.length / 2 ? 'story.runnerUpChanged' : 'story.runnerUpClosest', { map: winner })}
                </p>
            </div>
            <ul className={cn("grid min-h-0 flex-1 grid-cols-[repeat(auto-fit,minmax(230px,1fr))] gap-1 overflow-hidden", SHADOW)}>
                {regions.map((region, i) => (
                    <li key={region.name} className="story-band relative flex min-w-0 flex-col justify-end gap-1.5 overflow-hidden pt-[2.4cqh] pr-4 pb-[3cqh] pl-[clamp(24px,2.4cqw,44px)]" style={{ background: PHOTO, ...delay(1 + i * 0.5) }}>
                        <MapPhoto map={maps[i].map} serverId={recap.server_id} className="story-zoom" style={delay(1 + i * 0.5)} />
                        <span aria-hidden className="absolute inset-0 bg-[linear-gradient(to_top,rgba(12,6,10,.88)_0,rgba(12,6,10,.66)_min(120px,62%),rgba(12,6,10,.04)_min(300px,105%))]" />
                        <span className="relative text-[clamp(16px,1.9cqmin,20px)] font-semibold" style={{ color: REGION_TINTS[region.name] ?? PINK }}>
                            {region.name}, {t('windowTime', { start: region.start_utc, end: region.end_utc })}
                        </span>
                        <span className="relative line-clamp-2 text-[clamp(20px,min(3.6cqmin,2.1cqw+6px),36px)]/[1.1] font-extrabold tracking-[-.035em]"><MapName name={maps[i].map} /></span>
                        <span className="relative text-[clamp(17px,2.2cqmin,24px)] font-medium">{t('hours', hours(maps[i].hours))}</span>
                    </li>
                ))}
            </ul>
        </div>,
    };
}

function creatorsScene({ recap, format: { t, num } }: SceneInput): Scene | null {
    const creators = recap.creators.slice(0, 5);
    if (creators.length < 2) return null;
    const { few } = creatorFacts({ ...recap, creators });
    return {
        id: 'creators', seconds: 8, background: 'var(--rc-hot)', ink: WHITE,
        content: <div className="story-scene">
            <h2 className="story-up" style={delay(0.3)}>{t('story.theyBuilt')}</h2>
            <ol className="flex flex-col">
                {creators.map((creator, i) => (
                    <li key={creator.name} className="story-side grid grid-cols-[1.6em_minmax(0,1fr)_auto] items-baseline py-[1.5cqh] text-[clamp(20px,5cqmin,46px)] font-bold tracking-[-.035em]" style={delay(0.8 + i * 0.25)}>
                        <span>{i + 1}</span>
                        <span className="pr-3 wrap-anywhere">{creator.name}</span>
                        <span className="tabular-nums">{num(creator.player_hours)}</span>
                    </li>
                ))}
            </ol>
            <p className="story-up text-[clamp(17px,2.6cqmin,24px)]/[1.35] font-medium" style={delay(2.6)}>
                {t('story.creatorsNote')}
                {few && ' ' + t('story.creatorsFew', { name: few.creator.name, count: few.creator.maps })}
            </p>
        </div>,
    };
}

function playersIntroScene({ recap, name, format: { t } }: SceneInput): Scene | null {
    if (recap.players.top.length === 0) return null;
    return {
        id: 'playersIntro', seconds: 4, background: 'var(--rc-violet)', ink: WHITE,
        content: <div className="story-scene [--gap:7cqh]">
            <h2 className="story-interlude story-pop" style={delay(0.3)}>{t.rich('story.nowPlayers', { br: () => <br /> })}</h2>
            <p className="story-up max-w-[26em] text-[clamp(20px,3.6cqmin,36px)]/[1.35] font-medium" style={delay(1)}>{t('story.thePeople', { name })}</p>
        </div>,
    };
}

function topPlayerScene({ recap, name, format: { t, num, hours } }: SceneInput): Scene | null {
    const [top] = recap.players.top;
    if (!top) return null;
    const { tryhard, casual, championOf } = playerFacts(recap, top);
    const share = shareOfYear(top.hours);
    const played = { b: bold, ...hours(top.hours) };
    const rows = [
        tryhard && { label: t(tryhard.rank === 1 ? 'story.onTryhardMost' : 'story.onTryhard'), value: t('story.shortHours', { value: num(tryhard.hours) }) },
        casual && { label: t(casual.rank !== 1 ? 'story.onCasual' : tryhard?.rank === 1 ? 'story.onCasualAgain' : 'story.onCasualMost'), value: t('story.shortHours', { value: num(casual.hours) }) },
        championOf > 0 && { label: t('story.championOf'), value: t('story.nOfM', { n: championOf, m: recap.players.champions.length }) },
    ].filter(Boolean);
    return {
        id: 'topPlayer', seconds: 8, ...PAGE,
        content: <Person player={top} large lead={t('story.nobodyMore', { name })} aside={<Figures rows={rows} />}>
            {share ? t.rich('story.shareOfYear', { ...played, ...share }) : t.rich('story.hoursOnServer', played)}
        </Person>,
    };
}

function devotedScene({ recap, format: { t, num, hours } }: SceneInput): Scene | null {
    const [top] = recap.most_played;
    const [first, ...rest] = recap.players.devoted;
    if (!top || !first) return null;
    const decimals = hourDecimals(recap.players.devoted.map(p => p.hours));
    const share = shareOf(first.hours, top.hours);
    const played = { b: bold, ...hours(first.hours, decimals[0]) };
    return {
        id: 'devoted', seconds: 8, background: INK, ink: WHITE,
        content: <Person player={first} lead={t('story.belongsTo', { map: top.map })} aside={rest.length > 0 && (
            <ol start={2} className="min-w-0 flex-[1_1_320px]">
                {rest.map((player, i) => (
                    <li key={player.id} className="story-side grid h-[clamp(28px,5.1cqh,54px)] grid-cols-[1.6em_auto_minmax(0,1fr)_auto] items-center gap-x-2.5 text-[clamp(16px,2.7cqh,24px)] font-semibold" style={delay(2.2 + i * 0.125)}>
                        <span className="tabular-nums" style={{ color: PINK }}>{i + 2}</span>
                        <RecapFace player={player} className="story-face-row" />
                        <PlayerName name={player.name} isAnonymous={player.is_anonymous} className={cn("truncate py-0.5", player.is_anonymous && "opacity-70")} />
                        <span className="font-extrabold tabular-nums">{num(player.hours, decimals[i + 1])}</span>
                    </li>
                ))}
            </ol>
        )}>
            {share ? t.rich('story.shareOfMap', { ...played, ...share }) : t.rich('story.hoursOnMap', played)}
        </Person>,
    };
}

function newcomerScene({ recap, name, format: { t, num, date, hours } }: SceneInput): Scene | null {
    const { newcomers: [newcomer], top } = recap.players;
    if (!newcomer) return null;
    const perDay = hoursADay(newcomer.hours, newcomer.first_seen, recap.tracked_until);
    const overall = placeIn(top, newcomer);
    const byType = [
        { label: t('story.onTryhard'), played: newcomer.tryhard_hours },
        { label: t('story.onCasual'), played: newcomer.casual_hours },
        { label: t('story.onMixed'), played: newcomer.mixed_hours },
    ];
    const rows = [
        ...byType.filter(({ played }) => Math.round(played) > 0).sort((a, b) => b.played - a.played)
            .map(({ label, played }) => ({ label, value: t('story.shortHours', { value: num(played) }) })),
        overall && { label: t('story.ofEveryone'), value: t('story.place', { n: overall.rank }) },
    ].filter(Boolean);
    return {
        id: 'newcomer', seconds: 8, background: 'var(--rc-mint)', ink: 'var(--rc-on-tint)',
        content: <Person player={newcomer} lead={t('newcomerOfYear')} aside={<Figures rows={rows} />}>
            {t.rich('story.newcomerJoined', { b: bold, ...hours(newcomer.hours), name, date: date(newcomer.first_seen) })}
            {perDay && ' ' + t('story.perDaySince', { count: perDay })}
        </Person>,
    };
}

function championsScene({ recap, format: { t, hours } }: SceneInput): Scene | null {
    const order = new Map(recap.most_played.map((map: RecapMap, i) => [map.map, i]));
    const champions = [...recap.players.champions].sort((a, b) => (order.get(a.map) ?? 99) - (order.get(b.map) ?? 99));
    if (champions.length < 2) return null;
    const columns = champions.length > 5 ? Math.ceil(champions.length / 2) : champions.length;
    return {
        id: 'champions', seconds: 10, background: INK, ink: WHITE, maps: champions.map(c => c.map),
        content: <div className="absolute inset-0 flex flex-col gap-[2.4cqh] overflow-hidden pt-20">
            <h2 className="story-up px-[6cqw] text-[clamp(30px,8cqmin,80px)]!" style={delay(0.3)}>{t('story.everyChampion')}</h2>
            <ol className={cn("story-champions", SHADOW)} style={{ '--columns': columns, '--columns-tall': champions.length > 3 ? 2 : 1 } as CSSProperties}>
                {champions.map((champion, i) => (
                    <li key={champion.map} className="story-pop relative flex min-h-0 min-w-0 flex-col justify-end gap-1.5 overflow-hidden px-3 py-2.5" style={{ background: PHOTO, ...delay(0.8 + i * 0.25) }}>
                        <RecapMapImage map={champion.map} serverId={recap.server_id} size="large" sizes="(max-width: 700px) 50vw, 20vw" />
                        <span aria-hidden className="absolute inset-0 bg-[linear-gradient(to_top,rgba(12,6,10,.9)_0,rgba(12,6,10,.62)_min(90px,75%),rgba(12,6,10,.05)_190px)]" />
                        <span className="relative flex min-w-0 items-center gap-2.5">
                            <RecapFace player={champion} className="story-face-tile" />
                            <span className="flex min-w-0 flex-col">
                                <PlayerName name={champion.name} isAnonymous={champion.is_anonymous} className="line-clamp-2 text-[clamp(16px,2.6cqmin,24px)] font-extrabold wrap-anywhere" />
                                <span className="text-[clamp(15px,2cqmin,18px)] font-semibold">{t('hours', hours(champion.hours))}</span>
                            </span>
                        </span>
                        <span className="relative line-clamp-2 text-[clamp(13px,1.9cqmin,17px)] font-medium text-[#ffd9f3]"><MapName name={champion.map} /></span>
                    </li>
                ))}
            </ol>
        </div>,
    };
}

function Tile({ index, className, children }: { index: number, className: string, children: ReactNode }) {
    return <li className={cn("story-tile story-in", className)} style={delay(0.6 + index * 0.15)}>{children}</li>;
}

function PhotoTile({ index, map, serverId, className, photoClassName, label, value }: { index: number, map: string, serverId: string, className: string, photoClassName?: string, label: string, value: string }) {
    return <Tile index={index} className={cn("bg-[#14100f] text-white", className)}>
        <div className="story-zoom absolute inset-0">
            <RecapMapImage map={map} serverId={serverId} size="extra_large" sizes="(max-width: 700px) 100vw, 60vw" className={photoClassName} />
        </div>
        <span aria-hidden className="absolute inset-0 bg-[linear-gradient(to_top,rgba(12,6,10,.92)_0,rgba(12,6,10,.6)_45%,rgba(12,6,10,0)_85%)]" />
        <p>
            <span className="story-tile-label">{label}</span>
            <strong className="line-clamp-3" style={{ '--chars': map.length } as CSSProperties}><MapName name={map} /></strong>
            <span className="story-tile-value">{value}</span>
        </p>
    </Tile>;
}

function PlayerTile({ index, player, className, label, value }: { index: number, player: RecapPlayer, className: string, label: string, value: string }) {
    return <Tile index={index} className={cn("story-tile-player", className)}>
        <RecapFace player={player} className="story-tile-face" />
        <p>
            <span className="story-tile-label line-clamp-2">{label}</span>
            <strong className="line-clamp-2"><PlayerName name={player.name} isAnonymous={player.is_anonymous} /></strong>
            <span className="story-tile-value">{value}</span>
        </p>
    </Tile>;
}

function outroScene({ recap, name, recapPath, format: { t, num, hours }, replay }: SceneInput): Scene {
    const { most_played: [top], most_sessions: [sessions], players } = recap;
    const people = [
        { player: players.top[0], label: t('playerOfYear'), className: "bg-(--rc-sand) text-(--rc-on-tint)" },
        { player: players.newcomers[0], label: t('newcomerOfYear'), className: "bg-(--rc-mint) text-(--rc-on-tint)" },
        { player: players.devoted[0], label: top && t('story.mapChampion', { map: top.map }), className: "bg-(--rc-violet) text-white" },
    ].filter(({ player }) => player);
    const total = num(roundTotal(recap.totals.player_hours));
    const small = people.length + (sessions ? 1 : 0);
    return {
        id: 'outro', seconds: 0, ...PAGE, maps: [top?.map, sessions?.map].filter(Boolean),
        overlay: <div className="story-end">
            <h2 className="story-up" style={delay(0.4)}>{t('story.thatWas', { name })}</h2>
            <ul className="story-tiles" style={{ '--small': 12 / Math.max(1, small), '--people': people.length } as CSSProperties}>
                {top && <PhotoTile index={0} map={top.map} serverId={recap.server_id} className="story-tile-top"
                    label={t('mapOfYear')} value={t('story.hoursRunning', hours(top.hours))} />}
                <Tile index={1} className={cn("bg-(--rc-hot) text-white", top ? "story-tile-total" : "col-span-full")}>
                    <p>
                        <span className="story-tile-label">{t('story.together')}</span>
                        <RollingNumber value={total} start={1} step={0.12} className="story-tile-sum" />
                        <span className="story-tile-value">{t('story.hoursTogether')}</span>
                    </p>
                </Tile>
                {people.map(({ player, label, className }, i) => (
                    <PlayerTile key={label} index={i + 2} player={player} className={className} label={label} value={t('hours', hours(player.hours))} />
                ))}
                {sessions && <PhotoTile index={people.length + 2} map={sessions.map} serverId={recap.server_id} className="story-tile-sessions" photoClassName="recap-calm"
                    label={t('story.loadedTheMost')} value={t('story.sessionCount', { count: sessions.sessions })} />}
            </ul>
            <div className="story-actions story-up" style={delay(1.7)}>
                <Link href={recapPath} className="bg-(--rc-panel) text-white">{t('story.seeLists')}</Link>
                <button type="button" onClick={replay} className="text-(--rc-ink) shadow-[inset_0_0_0_2px_var(--rc-ink)]">{t('story.replay')}</button>
            </div>
        </div>,
    };
}

export const buildScenes = (input: SceneInput): Scene[] => [
    totalScene, countdownScene, topMapScene, mostSessionsScene, windowsScene, creatorsScene,
    playersIntroScene, topPlayerScene, devotedScene, newcomerScene, championsScene, outroScene,
].map(build => build(input)).filter(Boolean);
