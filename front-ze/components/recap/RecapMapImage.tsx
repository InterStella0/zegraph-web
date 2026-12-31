'use client'
import Image from "next/image";
import {ImageOff} from "lucide-react";
import {cn} from "components/lib/utils";
import {useMapImage} from "components/maps/useMapImage";
import {MapImage} from "types/maps";

type RecapMapImageProps = {
    map: string,
    serverId: string,
    size?: Exclude<keyof MapImage, 'map_name'>,
    sizes: string,
    alt?: string,
    priority?: boolean,
    className?: string,
}

export function RecapMapImage({ map, serverId, size = 'large', sizes, alt = '', priority = false, className }: RecapMapImageProps) {
    const { data: image, loading } = useMapImage(map, serverId, size);
    if (image) return <Image src={image} alt={alt} fill sizes={sizes} priority={priority} className={cn("object-cover", className)} />;
    return <span aria-hidden className="absolute inset-0 grid place-items-center bg-linear-to-br from-[#2a0528] to-[#86116b] text-[#ffc4ec]/50">
        {!loading && <ImageOff className="size-8" />}
    </span>;
}
