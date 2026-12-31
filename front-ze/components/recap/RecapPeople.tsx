import {ReactNode} from "react";
import {HoverPrefetchLink} from "components/ui/HoverPrefetchLink";
import {PlayerName} from "components/players/PlayerName";
import {cn} from "components/lib/utils";
import {RecapPlayer, ServerRecap} from "types/recap";
import {creatorFacts, hourDecimals, hoursADay, maxOf, playerFacts, shareOf, shareOfYear} from "utils/recap";
import {MapName} from "./MapName";
import {RankedList, RankedRow} from "./RankedList";
import {RecapCard, RecapSection} from "./RecapSection";
import {RecapFace} from "./RecapFace";
import {useRecapFormat} from "./useRecapFormat";

export const bold = (chunks: ReactNode) => <strong>{chunks}</strong>;

function CreatorFact({ value, children }: { value: string, children: ReactNode }) {
    return <div>
        <p className="text-[clamp(44px,5cqw,64px)]/none font-extrabold tracking-[-.05em]">{value}</p>
        <p className="mt-2! text-[17px]/[1.45] wrap-anywhere">{children}</p>
    </div>;
}

export function RecapCreators({ recap }: { recap: ServerRecap }) {
    const { t, num } = useRecapFormat();
    const { creators } = recap;
    if (creators.length === 0) return null;
    const { leader, few, single } = creatorFacts(recap);
    const fewShare = few && shareOf(few.creator.top_map_player_hours, few.creator.player_hours);
    const cell = "border-b border-(--rc-line) py-[11px] group-last:border-b-0";
    return <RecapSection title={t('creatorsTitle')} description={t('creatorsDescription')}>
        <div className="flex flex-wrap items-stretch gap-4">
            <div className="min-w-0 flex-[999_1_min(560px,100%)] rounded-[10px] border border-(--rc-line) bg-(--rc-card) px-[clamp(14px,2cqw,28px)] py-3">
                <table className="w-full border-separate border-spacing-0 text-base tabular-nums">
                    <thead className="text-sm text-(--rc-muted)">
                        <tr className="*:border-b *:border-(--rc-line) *:py-3 *:font-medium">
                            <th scope="col" className="w-[14%] text-left @min-[600px]:w-[10%]">{t('rank')}</th>
                            <th scope="col" className="px-2 text-left">{t('creator')}</th>
                            <th scope="col" className="w-[14%] px-2 text-right">{t('maps')}</th>
                            <th scope="col" className="w-[28%] text-right">{t('playerHours')}</th>
                        </tr>
                    </thead>
                    <tbody>
                        {creators.map((creator, i) => (
                            <tr key={creator.name} className="group">
                                <td className={cn(cell, "text-(--rc-muted)")}>{i + 1}</td>
                                <th scope="row" className={cn(cell, "px-2 text-left font-semibold wrap-anywhere")}>{creator.name}</th>
                                <td className={cn(cell, "px-2 text-right")}>{num(creator.maps)}</td>
                                <td className={cn(cell, "text-right font-bold")}>{num(creator.player_hours)}</td>
                            </tr>
                        ))}
                    </tbody>
                </table>
            </div>
            <div className="flex flex-[1_1_min(340px,100%)] flex-col justify-between gap-7 rounded-[10px] bg-(--rc-panel) px-7 py-8 text-(--rc-panel-ink)">
                <CreatorFact value={t('mapCount', { count: leader.creator.maps })}>
                    {t('creatorLeader', { count: leader.creator.maps, name: leader.creator.name, percent: Math.max(1, leader.percent) })}
                </CreatorFact>
                {few && <CreatorFact value={t('mapCount', { count: few.creator.maps })}>
                    {t('creatorFew', { name: few.creator.name, rank: few.rank })}
                    {fewShare && ' ' + t('creatorFewTop', { map: few.creator.top_map, ...fewShare })}
                </CreatorFact>}
                {single && <CreatorFact value={t('mapCount', { count: 1 })}>
                    {t('creatorSingle', { name: single.creator.name, count: creators.length })}
                </CreatorFact>}
            </div>
        </div>
    </RecapSection>;
}

function PlayerCard({ player, title, href, className, children }: { player: RecapPlayer, title: string, href: string, className: string, children: ReactNode }) {
    const name = <PlayerName name={player.name} isAnonymous={player.is_anonymous} hiddenFromOthers={player.hidden_from_others} />;
    return <div className={cn("recap-rise flex flex-wrap items-center gap-x-6 gap-y-5 rounded-[10px] p-7 [--muted-foreground:currentColor]", className)}>
        <RecapFace player={player} className="size-28" />
        <div className="flex min-w-0 flex-[1_1_240px] flex-col gap-1">
            <h3 className="recap-kicker">{title}</h3>
            <p className="recap-player-name wrap-anywhere">
                {player.is_anonymous ? name : <HoverPrefetchLink href={href} className="hover:underline">{name}</HoverPrefetchLink>}
            </p>
            <p className="mt-1.5! text-[17px]/[1.45]">{children}</p>
        </div>
    </div>;
}

export function RecapPlayers({ recap, name, serverPath }: { recap: ServerRecap, name: string, serverPath: string }) {
    const { t, num, date, hours } = useRecapFormat();
    const { top: [top], newcomers: [newcomer], devoted, champions } = recap.players;
    if (!top) return null;
    const profile = (player: RecapPlayer) => `${serverPath}/players/${player.id}`;
    const share = shareOfYear(top.hours);
    const { tryhard, casual } = playerFacts(recap, top);
    const alsoFirst = tryhard?.rank === 1 && casual?.rank === 1 ? t('alsoFirstBoth', { tryhard: num(tryhard.hours), casual: num(casual.hours) })
        : tryhard?.rank === 1 ? t('alsoFirstTryhard', { hours: num(tryhard.hours) })
        : casual?.rank === 1 ? t('alsoFirstCasual', { hours: num(casual.hours) })
        : null;
    const perDay = newcomer && hoursADay(newcomer.hours, newcomer.first_seen, recap.tracked_until);

    const rows = (players: RecapPlayer[], key: (player: RecapPlayer, i: number) => string, map?: (i: number) => string): RankedRow[] => {
        const decimals = hourDecimals(players.map(p => p.hours));
        const max = maxOf(players.map(p => p.hours));
        return players.map((player, i) => ({
            key: key(player, i),
            label: <>
                <PlayerName name={player.name} isAnonymous={player.is_anonymous} hiddenFromOthers={player.hidden_from_others} className={cn("wrap-anywhere", player.is_anonymous && "font-normal text-(--rc-muted)")} />
                {map && <span className="block text-sm font-normal text-(--rc-muted)"><MapName name={map(i)} /></span>}
            </>,
            value: num(player.hours, decimals[i]),
            share: max > 0 ? player.hours / max : 0,
            href: player.is_anonymous ? null : profile(player),
            face: <RecapFace player={player} className="size-[30px]" />,
        }));
    };

    return <RecapSection title={t('playersTitle', { name })} description={t('playersDescription', { name })}>
        <div className="grid gap-4 @min-[900px]:grid-cols-2">
            <PlayerCard player={top} title={t('playerOfYear')} href={profile(top)} className={cn("bg-(--rc-panel) text-(--rc-panel-ink)", !newcomer && "@min-[900px]:col-span-2")}>
                {share
                    ? t.rich('playerHoursShare', { b: bold, ...hours(top.hours), ...share })
                    : t.rich('playerHoursOnly', { b: bold, ...hours(top.hours) })}
                {alsoFirst && ' ' + alsoFirst}
            </PlayerCard>
            {newcomer && <PlayerCard player={newcomer} title={t('newcomerOfYear')} href={profile(newcomer)} className="bg-(--rc-mint) text-(--rc-on-tint)">
                {t.rich('newcomerSince', { b: bold, ...hours(newcomer.hours), name, date: date(newcomer.first_seen) })}
                {perDay && ' ' + t('perDay', { count: perDay })}
            </PlayerCard>}
            {devoted.length > 0 && recap.most_played[0] && <RecapCard>
                <h3><span className="wrap-anywhere">{t('devotedTitle', { map: recap.most_played[0].map })}</span></h3>
                <p className="mt-0.5! mb-3! text-[15px] text-(--rc-muted)">{t('devotedUnit')}</p>
                <RankedList rows={rows(devoted, p => p.id)} color="var(--rc-bar)" />
            </RecapCard>}
            {champions.length > 0 && <RecapCard>
                <h3>{t('championsTitle', { count: recap.most_played.length })}</h3>
                <p className="mt-0.5! mb-3! text-[15px] text-(--rc-muted)">{t('championsUnit')}</p>
                <RankedList rows={rows(champions, (_, i) => champions[i].map, i => champions[i].map)} color="var(--rc-rose)" />
            </RecapCard>}
        </div>
    </RecapSection>;
}
