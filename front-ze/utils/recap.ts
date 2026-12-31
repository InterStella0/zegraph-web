import {RecapMap, RecapPlayer, RecapRegion, ServerRecap} from "types/recap";

const HOURS_PER_YEAR = 8760
const DAY_MS = 86_400_000

export type Share = 'half' | 'third' | 'quarter' | 'percent'

/** The strongest true "over a …" claim for a part of a whole, falling back to a plain percentage. */
export function shareOf(part: number, whole: number): {share: Share, percent: number} | null {
    if (!(whole > 0) || !(part > 0)) return null
    const ratio = part / whole
    const percent = Math.round(ratio * 100)
    if (percent < 1) return null
    const share = ratio > 1 / 2 ? 'half' : ratio > 1 / 3 ? 'third' : ratio > 1 / 4 ? 'quarter' : 'percent'
    return {share, percent}
}

export const shareOfYear = (hours: number) => shareOf(hours, HOURS_PER_YEAR)

/** Large totals are shown rounded; everything else to the hour. */
export function roundTotal(hours: number): number {
    const step = hours >= 100_000 ? 100 : hours >= 1_000 ? 10 : 1
    return Math.round(hours / step) * step
}

/** How long a number of hours is when played back to back. */
export function backToBack(hours: number): {unit: 'years' | 'days', count: number} | null {
    const years = hours / HOURS_PER_YEAR
    if (years >= 20) return {unit: 'years', count: Math.round(years / 5) * 5}
    if (years >= 1.5) return {unit: 'years', count: Math.round(years)}
    const days = Math.round(hours / 24)
    return days >= 2 ? {unit: 'days', count: days} : null
}

/** Whole hours, with a decimal only where a neighbour in the list would otherwise look equal. */
export function hourDecimals(values: number[]): number[] {
    const looksEqual = (a: number, b: number | undefined) =>
        b !== undefined && Math.round(a) === Math.round(b) && a.toFixed(1) !== b.toFixed(1)
    return values.map((value, i) => value < 10 || looksEqual(value, values[i - 1]) || looksEqual(value, values[i + 1]) ? 1 : 0)
}

export const maxOf = (values: number[]) => Math.max(0, ...values)

const mapNames = (maps: RecapMap[]) => new Set(maps.map(m => m.map))
export const sharedMaps = (a: RecapMap[], b: RecapMap[]) => {
    const names = mapNames(b)
    return a.filter(m => names.has(m.map)).length
}

export const minutesPerSession = (map: RecapMap) => map.sessions > 0 ? Math.round(map.hours * 60 / map.sessions) : 0

/** The maps each region has in its list that no other region has. */
export function regionOnlyMaps(regions: RecapRegion[]): Set<string>[] {
    const seen = new Map<string, number>()
    for (const region of regions)
        for (const {map} of region.maps) seen.set(map, (seen.get(map) ?? 0) + 1)
    return regions.map(region => new Set(region.maps.map(m => m.map).filter(map => seen.get(map) === 1)))
}

export function regionFacts(allRegions: RecapRegion[]) {
    const regions = allRegions.filter(r => r.maps.length > 0)
    const only = regionOnlyMaps(regions)
    const winners = new Set(regions.map(r => r.maps[0].map))
    const mostOnly = only.reduce((best, maps, i) => maps.size > only[best].size ? i : best, 0)
    const seconds = regions.map(r => r.maps[1]?.map).filter(Boolean)
    return {
        regions, only,
        winner: regions.length > 1 && winners.size === 1 ? regions[0].maps[0].map : null,
        allWinnersDiffer: regions.length > 1 && winners.size === regions.length,
        distinctive: only[mostOnly]?.size > 0 ? {region: regions[mostOnly], count: only[mostOnly].size} : null,
        everySecond: seconds.length === regions.length,
        distinctSeconds: new Set(seconds).size,
    }
}

export function heroFacts(recap: ServerRecap) {
    const top = recap.most_played[0]
    if (!top) return null
    const {regions} = regionFacts(recap.by_region)
    const windowsWon = regions.filter(r => r.maps[0].map === top.map).length
    return {
        top, windowsWon,
        windows: regions.length,
        days: Math.floor(top.hours / 24),
        firstOnPlayerHours: recap.most_player_hours[0]?.map === top.map,
        firstOnSessions: recap.most_sessions[0]?.map === top.map,
        firstInEveryWindow: regions.length > 1 && windowsWon === regions.length,
    }
}

export function creatorFacts({creators, totals}: ServerRecap) {
    const [leader] = creators
    const rest = creators.map((creator, i) => ({creator, rank: i + 1})).slice(1)
    const few = rest.filter(({creator}) => creator.maps > 1 && creator.maps <= 5)
        .sort((a, b) => a.creator.maps - b.creator.maps || a.rank - b.rank)[0] ?? null
    return {
        leader: leader && {creator: leader, percent: Math.round(leader.player_hours / (totals.player_hours || 1) * 100)},
        few: few && {...few, percent: Math.round(few.creator.top_map_player_hours / (few.creator.player_hours || 1) * 100)},
        single: rest.find(({creator}) => creator.maps === 1) ?? null,
    }
}

/** A player's place in a list, or null. Anonymous rows have random ids, so they never match. */
export function placeIn(list: RecapPlayer[], player: RecapPlayer): {rank: number, hours: number} | null {
    if (player.is_anonymous) return null
    const index = list.findIndex(p => !p.is_anonymous && p.id === player.id)
    return index < 0 ? null : {rank: index + 1, hours: list[index].hours}
}

export function playerFacts(recap: ServerRecap, player: RecapPlayer) {
    const {players} = recap
    return {
        overall: placeIn(players.top, player),
        tryhard: placeIn(players.tryhard, player),
        casual: placeIn(players.casual, player),
        championOf: player.is_anonymous ? 0 : players.champions.filter(c => !c.is_anonymous && c.id === player.id).length,
    }
}

/** Whole hours a day between two dates, or null when it is under one. */
export function hoursADay(hours: number, from: string, until: string): number | null {
    const days = Math.max(1, (Date.parse(until) - Date.parse(from)) / DAY_MS)
    const perDay = Math.floor(hours / days)
    return perDay >= 1 && days >= 7 ? perDay : null
}

/** Whether tracking missed enough of the start or end of the year to be worth saying. */
export const trackedPart = ({tracked_from, tracked_until}: ServerRecap) => ({
    startedLate: Date.parse(tracked_from) > Date.UTC(2026, 0, 4),
    stoppedEarly: Date.parse(tracked_until) < Date.UTC(2026, 11, 29),
})
