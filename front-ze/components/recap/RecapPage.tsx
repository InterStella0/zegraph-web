import Link from "next/link";
import {ServerRecap} from "types/recap";
import {RecapIntro, RecapTopMap} from "./RecapHero";
import {RecapMostPlayed, RecapTotals, RecapTypes, RecapWindows} from "./RecapMaps";
import {RecapCreators, RecapPlayers} from "./RecapPeople";
import {useRecapFormat} from "./useRecapFormat";
import {RecapLabel} from "./recapLabel";
import "./recap.css";

type RecapPageProps = { recap: ServerRecap, label: RecapLabel, serverPath: string }

function RecapClosing({ recap, label, serverPath }: RecapPageProps) {
    const { t, dateTime } = useRecapFormat();
    return <div className="bg-(--rc-panel) text-(--rc-panel-ink)">
        <div className="mx-auto flex max-w-[1320px] flex-wrap justify-between gap-x-[72px] gap-y-8 px-5 py-14">
            <p className="flex-[1_1_min(340px,100%)] text-[clamp(28px,3.4cqw,46px)]/[1.12] font-bold tracking-[-.03em] text-balance!">{t('thanks', { name: label.name })}</p>
            <div className="flex max-w-[620px] flex-[1_1_min(420px,100%)] flex-col gap-3 text-[15px]/[1.6]">
                <p>
                    {t('coverage', { server: recap.server_name, from: dateTime(recap.tracked_from), until: dateTime(recap.tracked_until) })}
                    {label.hasSiblings && ' ' + t('coverageOthers', { community: label.community })}
                </p>
                <p>{t('explain')}</p>
                <p><Link href={serverPath} className="inline-block leading-[44px] font-semibold text-white underline underline-offset-4">{t('liveStats')}</Link></p>
            </div>
        </div>
    </div>;
}

export function RecapPage(props: RecapPageProps) {
    const { recap, label: { name }, serverPath } = props;
    return <div data-recap className="recap-page">
        <div className="mx-auto flex max-w-[1320px] flex-col gap-[clamp(72px,8cqw,104px)] px-5 pt-14 pb-[72px]">
            <RecapIntro recap={recap} name={name} path={`${serverPath}/recap/2026`} />
            <RecapTopMap recap={recap} serverPath={serverPath} />
            <RecapMostPlayed recap={recap} serverPath={serverPath} />
            <RecapTotals recap={recap} serverPath={serverPath} />
            <RecapTypes recap={recap} serverPath={serverPath} />
            <RecapWindows recap={recap} serverPath={serverPath} />
            <RecapCreators recap={recap} />
            <RecapPlayers recap={recap} name={name} serverPath={serverPath} />
        </div>
        <RecapClosing {...props} />
    </div>;
}
