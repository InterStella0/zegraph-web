import {cn} from "components/lib/utils";
import {PlayerAvatar} from "components/players/PlayerAvatar";
import {RecapPlayer} from "types/recap";

export function RecapFace({ player, className }: { player: RecapPlayer, className?: string }) {
    return <span aria-hidden className={cn("recap-face", className)}>
        <PlayerAvatar uuid={player.id} name={player.is_anonymous ? '' : player.name} anonymous={player.is_anonymous} width={128} height={128} />
    </span>;
}
