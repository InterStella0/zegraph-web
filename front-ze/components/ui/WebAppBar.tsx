'use client'
import LoginButton from "./LoginButton";
import {Server} from "types/community";
import NavDrawerButton from "./NavDrawerButton";
import PagesNavigation from "./PagesNavigation";
import ServerIndicator from "./ServerIndicator";
import {Dispatch, use} from "react";
import {SteamProfile} from "types/steam";
import LanguageToggle from "./LanguageToggle";
import Link from "./Link";
import {Logo} from "./CommunitySelector";
import DiscordButton from "./DiscordButton";


export default function WebAppBar(
    { userPromise, discordMembersPromise, server, setDisplayCommunity, hasRecapPromise }
    : { server: Server | null, userPromise: Promise<SteamProfile> | null, discordMembersPromise: Promise<number | null>, setDisplayCommunity: Dispatch<boolean>, hasRecapPromise?: Promise<boolean> }
) {
    const user = use(userPromise)
    const hasRecap = hasRecapPromise ? use(hasRecapPromise) : false
    return (
        <header className="site-header @container sticky top-0 z-50 w-full border-b border-border/40 bg-background/95 backdrop-blur supports-[backdrop-filter]:bg-background/60">
            <nav className="container mx-auto flex h-16 max-w-screen-2xl items-center justify-between px-4 sm:px-6 lg:px-8">
                <div className="flex min-w-0 items-center gap-4">
                    <div className="min-[750px]:hidden">
                        <NavDrawerButton server={server} user={user} hasRecap={hasRecap} />
                    </div>
                    {!server && <Link href="/" className="flex-shrink-0">
                        <Logo />
                    </Link>}
                    {/* Desktop has the sidebar, so only the mobile indicator below opens the drawer. */}
                    <div className="hidden min-w-0 @min-[880px]:block min-[1200px]:block">
                        <ServerIndicator server={server} setDisplayCommunity={null} />
                    </div>
                </div>

                <div className={`hidden min-[750px]:flex flex-1 items-center justify-center ${hasRecap ? 'px-2 @min-[1000px]:px-6' : 'px-6'}`}>
                    <div className={`flex ${hasRecap ? 'gap-2.5 @min-[880px]:whitespace-nowrap @min-[1000px]:gap-6' : 'gap-6'}`}>
                        <PagesNavigation server={server} hasRecap={hasRecap} />
                    </div>
                </div>

                <div className="flex min-[750px]:hidden flex-1 items-center justify-center px-4">
                    <ServerIndicator server={server} setDisplayCommunity={setDisplayCommunity} />
                </div>

                <div className="flex shrink-0 items-center gap-3">
                    <div className="hidden min-[750px]:flex items-center gap-2">
                        <DiscordButton membersPromise={discordMembersPromise} />
                        <LanguageToggle />
                        <LoginButton user={user} steamLabelClassName={server ? "hidden @min-[1060px]:block" : "hidden @min-[880px]:block"} />
                    </div>
                    <div className="min-[750px]:hidden">
                        <DiscordButton membersPromise={discordMembersPromise} />
                    </div>
                </div>
            </nav>
        </header>
    )
}