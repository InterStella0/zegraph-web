import {Metadata} from "next";
import {getMapImage} from "utils/generalUtils";
import {roundTotal} from "utils/recap";
import {serverMetadata} from "../../serverMetadata";
import {getRecap, getRecapLabel} from "./getRecap";

export function recapMetadata(params: Promise<{ server_slug: string }>, titleKey: string, path: string): Promise<Metadata> {
    return serverMetadata(params, async (server, t) => {
        const [recap, { name }] = await Promise.all([getRecap(server.id), getRecapLabel(server)]);
        const top = recap?.most_played[0];
        const image = top && await getMapImage(server.id, top.map);
        return {
            title: t(titleKey, { name }),
            description: top
                ? t('recapDescription', { name, hours: roundTotal(recap.totals.player_hours), map: top.map })
                : t('recapDescriptionShort', { name }),
            path,
            social: { images: image ? [image.extra_large] : null },
        };
    });
}
