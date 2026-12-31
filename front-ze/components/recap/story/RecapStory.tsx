'use client'
import {KeyboardEvent, ReactNode, useCallback, useEffect, useMemo, useRef, useState} from "react";
import Link from "next/link";
import {useRouter} from "next/navigation";
import {Pause, Play, Volume2, VolumeX, X} from "lucide-react";
import {loadMapImage} from "lib/batchLoader";
import {ServerRecap} from "types/recap";
import {PlayIcon} from "../RecapHero";
import {useRecapFormat} from "../useRecapFormat";
import {buildScenes, Scene} from "./scenes";
import {hasSongs, StoryMusic} from "./storyMusic";
import {StoryPetals} from "./StoryPetals";
import "../recap.css";
import "./story.css";

const WIPE_MS = 900;

function ProgressBar({ scenes, index, paused, onDone }: { scenes: Scene[], index: number, paused: boolean, onDone: () => void }) {
    return <div aria-hidden className="flex gap-1">
        {scenes.map((scene, i) => (
            <span key={scene.id} className="relative h-1 flex-1 overflow-hidden rounded-sm">
                <span className="absolute inset-0 bg-current opacity-30" />
                {(i < index || (i === index && !scene.seconds)) && <span className="absolute inset-0 bg-current" />}
                {i === index && scene.seconds > 0 && <span
                    className="story-fill absolute inset-0 bg-current"
                    style={{ animationDuration: `${scene.seconds}s`, animationPlayState: paused ? 'paused' : 'running' }}
                    onAnimationEnd={onDone}
                />}
            </span>
        ))}
    </div>;
}

function Control({ label, onClick, children }: { label: string, onClick: () => void, children: ReactNode }) {
    return <button type="button" className="story-control" aria-label={label} title={label} onClick={onClick}>{children}</button>;
}

export function RecapStory({ recap, name, recapPath }: { recap: ServerRecap, name: string, recapPath: string }) {
    const format = useRecapFormat();
    const { t } = format;
    const router = useRouter();
    const dialogRef = useRef<HTMLDialogElement>(null);
    const music = useRef<StoryMusic | null>(null);
    const [index, setIndex] = useState(-1);
    const [behind, setBehind] = useState('var(--rc-bg)');
    const [paused, setPaused] = useState(false);
    const [hidden, setHidden] = useState(false);
    const [sound, setSound] = useState(false);
    const stopped = paused || hidden;

    const go = useCallback((to: number) => {
        setIndex(to);
        setPaused(false);
    }, []);
    // eslint-disable-next-line react-hooks/exhaustive-deps
    const scenes = useMemo(() => buildScenes({ recap, name, recapPath, format, replay: () => go(0) }), [recap, name, recapPath, format.t, go]);
    const scene: Scene | undefined = scenes[index];
    const started = index >= 0;
    const last = index === scenes.length - 1;
    const next = () => { if (!last) go(index + 1); };
    const previous = () => { if (index > 0) go(index - 1); };

    const turnSound = (on: boolean) => {
        setSound(on);
        if (on && !music.current && typeof AudioContext !== 'undefined') {
            music.current = new StoryMusic();
            music.current.setPaused(stopped);
            if (scene) void music.current.play(scene.id);
        }
        music.current?.setSound(on);
    };
    const begin = (withSound: boolean) => {
        turnSound(withSound);
        go(0);
    };

    useEffect(() => {
        const dialog = dialogRef.current;
        if (!dialog.matches(':modal')) {
            dialog.close();
            dialog.showModal();
        }
        dialog.focus();
        const onVisibility = () => setHidden(document.hidden);
        document.addEventListener('visibilitychange', onVisibility);
        return () => {
            document.removeEventListener('visibilitychange', onVisibility);
            music.current?.close();
            music.current = null;
        };
    }, []);

    useEffect(() => {
        if (!scene) return;
        void music.current?.play(scene.id);
        void music.current?.swoosh();
        const timer = setTimeout(() => setBehind(scene.background), WIPE_MS);
        return () => clearTimeout(timer);
    }, [scene?.id]);

    useEffect(() => {
        music.current?.setPaused(stopped);
    }, [stopped]);

    useEffect(() => {
        const upcoming = index < 0 ? scenes.slice(0, 3) : scenes.slice(index + 1, index + 3);
        for (const map of new Set(upcoming.flatMap(s => s.maps ?? []))) void loadMapImage(map, recap.server_id);
    }, [index, scenes, recap.server_id]);

    const onKeyDown = (event: KeyboardEvent) => {
        if (event.altKey || event.ctrlKey || event.metaKey) return;
        if (event.key === 'm' && hasSongs && started) return turnSound(!sound);
        if (!started) return;
        if (event.key === 'ArrowRight') next();
        else if (event.key === 'ArrowLeft') previous();
        else if (event.key === ' ' && !(event.target as HTMLElement).closest('button, a')) {
            event.preventDefault();
            setPaused(!paused);
        }
    };

    return <dialog
        ref={dialogRef}
        open
        data-recap
        tabIndex={-1}
        className="story"
        style={{ background: behind }}
        aria-label={t('story.label', { name })}
        onKeyDown={onKeyDown}
        onCancel={event => {
            event.preventDefault();
            router.push(recapPath);
        }}
    >
        {started && <h1 className="sr-only">{t('story.label', { name })}</h1>}
        <div aria-live="polite">
            {scene && <section key={scene.id} className="story-wipe absolute inset-0" style={{ background: scene.background, color: scene.ink }}>{scene.content}</section>}
        </div>
        {!started && <section className="story-scene items-start bg-(--rc-bg)">
            <p className="story-up text-[clamp(20px,3.6cqmin,36px)] font-semibold">{t('story.serverLine', { name })}</p>
            <h1 className="story-up" style={{ animationDelay: '.12s' }}>{t.rich('story.cover', { br: () => <br /> })}</h1>
            <div className="story-up relative z-4 mt-[2cqh] flex flex-wrap items-center gap-x-5 gap-y-3" style={{ animationDelay: '.3s' }}>
                <button type="button" onClick={() => begin(hasSongs)} className="flex cursor-pointer items-center gap-3 rounded-full bg-(--rc-panel) px-8 py-[18px] text-xl font-bold text-white">
                    <PlayIcon className="story-beat h-5 w-[18px]" />
                    {t(hasSongs ? 'story.playWithSound' : 'story.play')}
                </button>
                {hasSongs && <button type="button" onClick={() => begin(false)} className="cursor-pointer px-2 py-4 text-[17px] font-semibold underline underline-offset-[5px]">
                    {t('story.playMuted')}
                </button>}
            </div>
        </section>}

        <StoryPetals scene={index} paused={stopped} />

        {started && <div className="pointer-events-none absolute inset-0 z-4 flex" style={{ color: scene.ink }}>
            <button type="button" className="story-tap flex-[28]" aria-label={t('story.previous')} onClick={previous} />
            {last ? <span className="flex-[72]" /> : <button type="button" className="story-tap flex-[72]" aria-label={t('story.next')} onClick={next} />}
        </div>}
        <div aria-live="polite">{scene?.overlay}</div>
        <div className="pointer-events-none absolute inset-x-4 top-[max(14px,env(safe-area-inset-top))] z-5" style={{ color: scene?.ink }}>
            {started && <ProgressBar scenes={scenes} index={index} paused={stopped} onDone={next} />}
            <div className="mt-1 flex justify-end gap-1">
                {started && !last && <Control label={t(paused ? 'story.resume' : 'story.pause')} onClick={() => setPaused(!paused)}>
                    {paused ? <Play className="size-6 fill-current" /> : <Pause className="size-6 fill-current" />}
                </Control>}
                {started && hasSongs && <Control label={t(sound ? 'story.mute' : 'story.unmute')} onClick={() => turnSound(!sound)}>
                    {sound ? <Volume2 className="size-6" /> : <VolumeX className="size-6" />}
                </Control>}
                <Link href={recapPath} className="story-control" aria-label={t('story.leave')} title={t('story.leave')}><X className="size-6" /></Link>
            </div>
        </div>
    </dialog>;
}
