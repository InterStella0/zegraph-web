import Link from "next/link";
import {GAMES} from "utils/games";
import {backToBack, heroFacts, roundTotal, trackedPart} from "utils/recap";
import {ServerRecap} from "types/recap";
import {Figure} from "./RecapSection";
import {MapName} from "./MapName";
import {RecapMapImage} from "./RecapMapImage";
import {RecapFormat, useRecapFormat} from "./useRecapFormat";

export function PlayIcon({ className }: { className?: string }) {
    return <svg aria-hidden viewBox="0 0 18 20" className={className}><path d="M1 1.5v17L17 10z" fill="currentColor" /></svg>;
}

export function trackingNote({ t, date }: RecapFormat, recap: ServerRecap): string | null {
    const {startedLate, stoppedEarly} = trackedPart(recap);
    const notes = [
        startedLate && t('trackedSince', { date: date(recap.tracked_from) }),
        stoppedEarly && t('trackedUntil', { date: date(recap.tracked_until) }),
    ].filter(Boolean);
    return notes.length > 0 ? notes.join(' ') : null;
}

export function RecapIntro({ recap, name, path }: { recap: ServerRecap, name: string, path: string }) {
    const format = useRecapFormat();
    const { t, num } = format;
    const total = num(roundTotal(recap.totals.player_hours));
    const length = backToBack(recap.totals.player_hours);
    const note = trackingNote(format, recap);
    return <section className="flex flex-col">
        <div className="flex flex-wrap items-center justify-between gap-x-8 gap-y-4">
            <h1>{t('title', { name })}</h1>
            <Link href={`${path}/story`} className="recap-play inline-flex items-center gap-3 rounded-full bg-(--rc-panel) px-[26px] py-[15px] text-[17px]/[1.3] font-bold text-white transition-colors hover:bg-[#be185d]">
                <PlayIcon className="h-[18px] w-4" />
                {t('play')}
            </Link>
        </div>
        <p className="recap-total" style={{ '--chars': Math.max(5, total.length) } as React.CSSProperties}>{total}</p>
        <div className="mt-[clamp(32px,5cqw,72px)] flex flex-wrap items-end justify-between gap-x-16 gap-y-8">
            <div className="max-w-[560px] flex-[1_1_min(320px,100%)]">
                <p className="text-[clamp(20px,2cqw,26px)]/[1.35] font-medium">
                    {t('intro', { game: GAMES[recap.game]?.label ?? 'none' })}
                    {length && ' ' + t(length.unit === 'years' ? 'backToBackYears' : 'backToBackDays', { count: length.count })}
                </p>
                {note && <p className="mt-3! text-[15px] text-(--rc-muted)">{note}</p>}
            </div>
            <dl className="flex flex-wrap gap-x-14 gap-y-6">
                <Figure label={t('mapSessions')} value={num(recap.totals.map_sessions)} className="text-[40px]/[1.1] tracking-[-.03em]" labelClassName="text-(--rc-muted)" />
                <Figure label={t('mapHours')} value={num(roundTotal(recap.totals.map_hours))} className="text-[40px]/[1.1] tracking-[-.03em]" labelClassName="text-(--rc-muted)" />
            </dl>
        </div>
    </section>;
}

export function RecapTopMap({ recap, serverPath }: { recap: ServerRecap, serverPath: string }) {
    const { t, num } = useRecapFormat();
    const facts = heroFacts(recap);
    if (!facts) return null;
    const { top, days, windows, windowsWon, firstInEveryWindow, firstOnPlayerHours, firstOnSessions } = facts;
    const claim = firstInEveryWindow
        ? t(firstOnPlayerHours ? 'firstOnAll' : 'firstOnHoursAndWindows', { windows })
        : t(firstOnPlayerHours ? 'firstOnHoursAndPlayers' : 'firstOnHours');
    return <section className="relative flex min-h-[min(640px,130cqw)] flex-col justify-end overflow-hidden rounded-xl bg-[#14100f] text-white @min-[600px]:min-h-[640px]">
        <RecapMapImage map={top.map} serverId={recap.server_id} size="extra_large" sizes="(max-width: 1320px) 100vw, 1280px" alt={top.map} priority />
        <div aria-hidden className="absolute inset-0 bg-[linear-gradient(to_top,rgba(12,6,10,.94)_0%,rgba(12,6,10,.8)_34%,rgba(12,6,10,0)_72%)]" />
        <div className="relative flex flex-wrap items-end justify-between gap-x-14 gap-y-6 p-[clamp(20px,3cqw,40px)]">
            <div className="flex max-w-[700px] flex-[1_1_min(420px,100%)] flex-col gap-3.5">
                <p className="text-[17px] font-semibold">
                    {top.creators.length > 0 ? t('mapOfYearBy', { creators: top.creators.join(', ') }) : t('mapOfYear')}
                </p>
                <h2 className="recap-hero-name"><Link href={`${serverPath}/maps/${top.map}`} className="inline-block min-h-[44px] hover:underline"><MapName name={top.map} /></Link></h2>
                <p className="text-lg/[1.5]">
                    {[
                        days >= 2 && t('nonstopDays', { count: days }),
                        claim,
                        !firstInEveryWindow && windows > 1 && windowsWon > 0 && t('firstInSome', { won: windowsWon, windows }),
                        firstOnSessions && t('alsoMostSessions'),
                    ].filter(Boolean).join(' ')}
                </p>
            </div>
            <dl className="flex flex-wrap gap-x-11 gap-y-5">
                <Figure label={t('hoursRunning')} value={num(top.hours, top.hours < 10 ? 1 : 0)} className="text-[52px]/[1.05] tracking-[-.04em]" />
                <Figure label={t('playerHoursUnit')} value={num(top.player_hours)} className="text-[52px]/[1.05] tracking-[-.04em]" />
            </dl>
        </div>
    </section>;
}
