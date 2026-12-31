import {ReactNode} from "react";
import {cn} from "components/lib/utils";

export function RecapSection({ title, description, children }: { title: ReactNode, description?: ReactNode, children: ReactNode }) {
    return <section className="flex flex-col gap-7">
        <div className="flex flex-col gap-2">
            <h2>{title}</h2>
            {description && <p className="max-w-[700px] text-[17px] text-(--rc-muted)">{description}</p>}
        </div>
        {children}
    </section>;
}

export function RecapCard({ className, children }: { className?: string, children: ReactNode }) {
    return <div className={cn("recap-rise min-w-0 rounded-[10px] border border-(--rc-line) bg-(--rc-card) p-6", className)}>
        {children}
    </div>;
}

export function Figure({ label, value, className, labelClassName }: { label: ReactNode, value: ReactNode, className?: string, labelClassName?: string }) {
    return <div className="flex flex-col-reverse">
        <dt className={cn("text-[15px]", labelClassName)}>{label}</dt>
        <dd className={cn("font-bold", className)}>{value}</dd>
    </div>;
}
