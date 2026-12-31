import {ReactNode} from "react";
import {HoverPrefetchLink} from "components/ui/HoverPrefetchLink";
import {cn} from "components/lib/utils";

export type RankedRow = {
    key: string,
    label: ReactNode,
    value: ReactNode,
    /** Bar length, 0 to 1. */
    share: number,
    href?: string | null,
    face?: ReactNode,
}

export function RankedList({ rows, color, className }: { rows: RankedRow[], color: string, className?: string }) {
    return <ol className={cn("text-[15px]", className)}>
        {rows.map(({ key, label, value, share, href, face }, i) => {
            const cells = <>
                <span className="text-(--rc-muted) tabular-nums">{i + 1}</span>
                {face}
                <span className={cn("min-w-0 pr-3 font-medium", face && "pl-2.5")}>{label}</span>
                <span className="font-bold tabular-nums">{value}</span>
                <span aria-hidden className="col-start-2 -col-end-1 h-1 rounded-sm bg-(--rc-track)">
                    <span className="block h-1 rounded-sm" style={{ background: color, width: `${Math.min(1, share) * 100}%` }} />
                </span>
            </>;
            const row = cn(
                "grid min-h-[44px] gap-y-[5px] py-[7px]",
                face ? "grid-cols-[28px_auto_minmax(0,1fr)_auto] items-center" : "grid-cols-[28px_minmax(0,1fr)_auto] items-baseline",
            );
            return <li key={key}>
                {href
                    ? <HoverPrefetchLink href={href} className={cn(row, "hover:text-(--rc-hover) hover:underline")}>{cells}</HoverPrefetchLink>
                    : <div className={row}>{cells}</div>}
            </li>;
        })}
    </ol>;
}
