import {Fragment} from "react";

export function MapName({ name }: { name: string }) {
    const parts = name.split('_');
    return <span className="wrap-anywhere">
        {parts.map((part, i) => <Fragment key={i}>{part}{i < parts.length - 1 && <>_<wbr/></>}</Fragment>)}
    </span>;
}
