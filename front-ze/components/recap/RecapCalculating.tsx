'use client'
import {useRouter} from "next/navigation";
import {useEffect} from "react";
import {Skeleton} from "components/ui/skeleton";
import {fetchApiServerUrl, NotFoundError, range, StillCalculate} from "utils/generalUtils";
import {useRecapFormat} from "./useRecapFormat";
import "./recap.css";

const POLL_MS = 4000;

export function RecapCalculating({ serverId, name }: { serverId: string, name: string }) {
    const { t } = useRecapFormat();
    const router = useRouter();

    useEffect(() => {
        let timer: ReturnType<typeof setTimeout>;
        const controller = new AbortController();
        const poll = async () => {
            const ready = await fetchApiServerUrl(serverId, '/recap/2026', { cache: 'no-store', signal: controller.signal }, false)
                .then(result => !(result instanceof StillCalculate), error => error instanceof NotFoundError);
            if (controller.signal.aborted) return;
            if (ready) router.refresh();
            timer = setTimeout(poll, POLL_MS);
        };
        timer = setTimeout(poll, POLL_MS);
        return () => {
            clearTimeout(timer);
            controller.abort("Changed");
        };
    }, [serverId, router]);

    return <div data-recap className="recap-page">
        <div className="mx-auto flex max-w-[1320px] flex-col gap-10 px-5 pt-14 pb-[72px]">
            <div role="status" className="flex flex-col gap-3">
                <h1>{t('calculatingTitle', { name })}</h1>
                <p className="max-w-[560px] text-[17px] text-(--rc-muted)">{t('calculatingDescription')}</p>
            </div>
            <Skeleton aria-hidden className="h-[clamp(72px,20cqw,264px)] w-full rounded-xl bg-(--rc-track)" />
            <Skeleton aria-hidden className="h-[min(420px,100cqw)] w-full rounded-xl bg-(--rc-track)" />
            <div aria-hidden className="grid grid-cols-2 gap-4 @min-[700px]:grid-cols-4">
                {range(4).map(i => <Skeleton key={i} className="aspect-video w-full rounded-[10px] bg-(--rc-track)" />)}
            </div>
        </div>
    </div>;
}
