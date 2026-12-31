'use client'
import {useEffect, useRef} from "react";

type Petal = { x: number, y: number, size: number, fall: number, angle: number, spin: number, phase: number, reach: number }

const COUNT = 46;

const createPetal = (): Petal => ({
    x: Math.random(), y: Math.random(),
    size: 5 + Math.random() * 9,
    fall: 0.05 + Math.random() * 0.08,
    angle: Math.random() * Math.PI * 2,
    spin: (Math.random() - 0.5) * 2,
    phase: Math.random() * Math.PI * 2,
    reach: Math.random(),
});

function step(petal: Petal, gust: number, now: number, delta: number) {
    petal.x -= delta * (0.02 + gust * (1.1 + petal.reach * 1.3)) - Math.sin(now * 0.8 + petal.phase) * delta * 0.025;
    petal.y += delta * petal.fall * (1 - gust * 0.6);
    petal.angle += delta * petal.spin * (1 + gust * 9);
    if (petal.y > 1.06) { petal.y = -0.06; petal.x = Math.random(); }
    if (petal.x < -0.08) { petal.x = 1.08; petal.y = Math.random(); }
    if (petal.x > 1.09) petal.x = -0.07;
}

function draw(ctx: CanvasRenderingContext2D, petal: Petal, gust: number, width: number, height: number) {
    const size = petal.size * (1 + gust * (1 + petal.reach * 4.5));
    ctx.save();
    ctx.translate(petal.x * width, petal.y * height);
    ctx.rotate(petal.angle);
    ctx.scale(size, size);
    ctx.beginPath();
    ctx.moveTo(0, 0);
    ctx.bezierCurveTo(0.35, 0.15, 0.55, 0.6, 0.25, 1);
    ctx.lineTo(0, 0.92);
    ctx.lineTo(-0.25, 1);
    ctx.bezierCurveTo(-0.55, 0.6, -0.35, 0.15, 0, 0);
    ctx.fill();
    ctx.restore();
}

/** Petals over the whole story; each change of `scene` blows a gust through them. */
export function StoryPetals({ scene, paused }: { scene: number, paused: boolean }) {
    const canvasRef = useRef<HTMLCanvasElement>(null);
    const gust = useRef(0);
    const pausedRef = useRef(paused);

    useEffect(() => {
        pausedRef.current = paused;
    }, [paused]);

    useEffect(() => {
        if (scene > 0) gust.current = 1;
    }, [scene]);

    useEffect(() => {
        const canvas = canvasRef.current;
        const ctx = canvas?.getContext('2d');
        if (!ctx || window.matchMedia('(prefers-reduced-motion: reduce)').matches) return;

        let petals: Petal[] = [];
        let frame = 0;
        let last = performance.now();
        const render = (time: number) => {
            frame = requestAnimationFrame(render);
            const delta = Math.min(0.1, (time - last) / 1000);
            last = time;
            const { clientWidth: width, clientHeight: height } = canvas;
            const ratio = Math.min(2, window.devicePixelRatio || 1);
            const pixelWidth = Math.round(width * ratio), pixelHeight = Math.round(height * ratio);
            if (canvas.width !== pixelWidth || canvas.height !== pixelHeight) {
                canvas.width = pixelWidth;
                canvas.height = pixelHeight;
                const count = Math.round(COUNT * Math.min(1, Math.max(0.35, width * height / 900_000)));
                petals = Array.from({ length: count }, (_, i) => petals[i] ?? createPetal());
            } else if (pausedRef.current) return;

            if (!pausedRef.current) gust.current *= Math.exp(-delta * 2.6);
            ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
            ctx.clearRect(0, 0, width, height);
            ctx.fillStyle = '#f08cc0';
            ctx.globalAlpha = Math.min(1, 0.6 + gust.current * 0.4);
            for (const petal of petals) {
                if (!pausedRef.current) step(petal, gust.current, time / 1000, delta);
                draw(ctx, petal, gust.current, width, height);
            }
        };
        frame = requestAnimationFrame(render);
        return () => cancelAnimationFrame(frame);
    }, []);

    return <canvas ref={canvasRef} aria-hidden className="pointer-events-none absolute inset-0 z-3 size-full" />;
}
