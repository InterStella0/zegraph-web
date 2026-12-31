import {RECAP_SONGS, RECAP_TRANSITION_SOUND, RECAP_VOLUME, RecapSong} from "../recapSongs";
import type {SceneId} from "./scenes";

const FADE_SECONDS = 0.15

export const hasSongs = Object.keys(RECAP_SONGS).length > 0

export class StoryMusic {
    private context = new AudioContext()
    private master = this.context.createGain()
    private buffers = new Map<string, Promise<AudioBuffer | null>>()
    private current: {song: RecapSong, source: AudioBufferSourceNode, gain: GainNode} | null = null
    private startedAt: number | null = null
    private wanted: RecapSong | undefined

    constructor() {
        this.master.gain.value = 0
        this.master.connect(this.context.destination)
        for (const song of Object.values(RECAP_SONGS)) this.load(song.url)
        if (RECAP_TRANSITION_SOUND) this.load(RECAP_TRANSITION_SOUND)
    }

    private load(url: string): Promise<AudioBuffer | null> {
        let buffer = this.buffers.get(url)
        if (!buffer) {
            buffer = fetch(url)
                .then(response => response.ok ? response.arrayBuffer() : Promise.reject(response.status))
                .then(data => this.context.decodeAudioData(data))
                .catch(() => null)
            this.buffers.set(url, buffer)
        }
        return buffer
    }

    async play(scene: SceneId) {
        const song = RECAP_SONGS[scene]
        this.wanted = song
        if (song && song.url === this.current?.song.url) return
        const buffer = song ? await this.load(song.url) : null
        if (this.wanted !== song || this.context.state === 'closed') return

        const now = this.context.currentTime
        if (this.current) {
            const {source, gain} = this.current
            gain.gain.setTargetAtTime(0, now, FADE_SECONDS / 3)
            source.stop(now + FADE_SECONDS * 3)
            this.current = null
        }
        if (!song || !buffer) return

        const source = this.context.createBufferSource()
        const gain = this.context.createGain()
        source.buffer = buffer
        source.loop = true
        let offset = 0
        if (song.loop) {
            const [start, end] = song.loop
            source.loopStart = start
            source.loopEnd = end
            this.startedAt ??= now
            offset = start + (now - this.startedAt) % (end - start)
        }
        gain.gain.setValueAtTime(0, now)
        gain.gain.linearRampToValueAtTime(1, now + FADE_SECONDS)
        source.connect(gain).connect(this.master)
        source.start(now, offset)
        this.current = {song, source, gain}
    }

    async swoosh() {
        if (!RECAP_TRANSITION_SOUND) return
        const buffer = await this.load(RECAP_TRANSITION_SOUND)
        if (!buffer || this.context.state !== 'running') return
        const source = this.context.createBufferSource()
        source.buffer = buffer
        source.connect(this.master)
        source.start()
    }

    setSound(on: boolean) {
        this.master.gain.setTargetAtTime(on ? RECAP_VOLUME : 0, this.context.currentTime, 0.06)
    }

    setPaused(paused: boolean) {
        if (this.context.state === 'closed') return
        void (paused ? this.context.suspend() : this.context.resume())
    }

    close() {
        if (this.context.state !== 'closed') void this.context.close()
    }
}
