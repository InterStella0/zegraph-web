'use client'
import ResponsiveAppBar from "components/ui/ResponsiveAppBar";
import Announcement from "components/ui/Annoucement";
import Footer from "components/ui/Footer";
import {ReactNode, Suspense, use} from "react";
import {SteamProfile} from "types/steam";
import type {Announcement as AnnouncementData} from "types/announcements";
import {ServerSlugPromise} from "./util.ts";
import {useSidebar} from "../ServersShell";

export default function ResponsiveAppSelector(
    { children, serverPromise, user, discordMembersPromise, announcementsPromise, hasRecapPromise }: {children: ReactNode, serverPromise: ServerSlugPromise, user: Promise<SteamProfile | null>, discordMembersPromise: Promise<number | null>, announcementsPromise: Promise<AnnouncementData[]>, hasRecapPromise: Promise<boolean> }
) {
    const server = use(serverPromise)
    const { setDisplayCommunity } = useSidebar()
    return (
        <div className="grow min-w-0 overflow-x-clip">
            <div className="min-h-screen">
                <ResponsiveAppBar server={server} userPromise={user} discordMembersPromise={discordMembersPromise} setDisplayCommunity={setDisplayCommunity} hasRecapPromise={hasRecapPromise} />
                <Suspense fallback={null}>
                    <Announcement announcementsPromise={announcementsPromise} />
                </Suspense>
                {children}
            </div>
        <Footer />
        </div>
    )
}
