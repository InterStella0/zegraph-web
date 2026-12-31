import type {SceneId} from "./story/scenes";

export type RecapSong = {
    url: string,
    /** Start and end of the repeated part in seconds; the whole file repeats without it. */
    loop?: [number, number],
}

const calm: RecapSong = {url: '/recap/2026/loop-1.mp3', loop: [1, 9]}
const steady: RecapSong = {url: '/recap/2026/loop-2.mp3', loop: [1, 9]}
const lively: RecapSong = {url: '/recap/2026/loop-3.mp3', loop: [1, 9]}
const full: RecapSong = {url: '/recap/2026/loop-4.mp3', loop: [1, 9]}

/** The track behind each story scene. With none set, the story has no sound controls at all. */
export const RECAP_SONGS: Partial<Record<SceneId, RecapSong>> = {
    total: calm,
    countdown: steady,
    topMap: full,
    mostSessions: lively,
    windows: lively,
    creators: full,
    playersIntro: calm,
    topPlayer: full,
    devoted: lively,
    newcomer: lively,
    champions: full,
    outro: steady,
}

export const RECAP_TRANSITION_SOUND: string | null = '/recap/2026/swoosh.mp3'
export const RECAP_VOLUME = 0.85
