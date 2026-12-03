import {ReactNode, Suspense} from "react";
import {Metadata} from "next";
import {ThemeProvider} from "components/providers/theme-provider";
import {CommunityServerProvider} from "components/ui/ServerProvider";
import {getCommunity} from "./getCommunity";
import './globals.css'
import {DOMAIN, hasSession, socialMeta} from "utils/generalUtils.ts";
import {Toaster} from "components/ui/sonner";
import {SakuraBackground} from "components/backgrounds/SakuraBackground";
import {inter} from './fonts';
import {PostHogProvider} from "./providers.tsx";
import {AnnouncementsContainer} from "components/announcements/AnnouncementsContainer";
import {NotificationBannerLoader} from "components/notifications/NotificationBannerLoader";
import {DonorBanner} from "components/ui/DonorBanner";
import SteamProfileRefresher from "components/ui/SteamProfileRefresher";
import getServerUser from "./getServerUser";
import getDonorBanner from "./getDonorBanner";
import NextTopLoader from "nextjs-toploader";
import {NextIntlClientProvider} from "next-intl";
import {getLocale, getTranslations} from "next-intl/server";
import {DayjsLocaleProvider} from "components/providers/DayjsLocaleProvider";
import {SignedInProvider} from "components/auth/SignedIn";
import {GAME_ORDER, GAMES} from "utils/games";
import {ADS_ENABLED, ADSENSE_CLIENT_ID} from "utils/ads";

export async function generateMetadata(): Promise<Metadata> {
    const t = await getTranslations('metadata');
    const description = t('rootDescription');
    return {
        title: 'ZE Graph',
        description,
        metadataBase: new URL(DOMAIN),
        applicationName: 'ZE Graph',
        category: 'Games',
        creator: 'InterStella0',
        publisher: 'ZE Graph',
        authors: [{name: 'InterStella0'}],
        keywords: [
            'zombie escape', 'ze', 'zegraph', 'ze graph', 'zombie escape graph',
            'zombie escape servers', 'zombie escape communities', 'zombie escape stats',
            'zombie escape statistics', 'zombie escape analytics',
            ...GAME_ORDER.map(id => `${GAMES[id].label.replace(':', '').toLowerCase()} zombie escape`),
        ],
        ...socialMeta({title: 'ZE Graph', description, url: '/'}),
    }
}

export default async function RootLayout({children}: {children: ReactNode}) {
    const communities = getCommunity();
    const user = getServerUser();
    const donorBanner = getDonorBanner();
    const locale = await getLocale();
    const signedIn = await hasSession();
    return (
        <html lang={locale} className={inter.variable} data-auth={signedIn ? "1" : undefined} suppressHydrationWarning>
            <head>
                <link rel="icon" href="/favicon.ico" sizes="any" />
                <meta name="theme-color" content="#f48fb1" />
                {/* A plain tag rather than next/script: AdSense rejects the data-nscript attribute next/script adds.
                    This script also shows Google's consent message to EU/UK visitors once it is set up in AdSense. */}
                {ADS_ENABLED && (
                    <script
                        async
                        src={`https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js?client=${ADSENSE_CLIENT_ID}`}
                        crossOrigin="anonymous"
                    ></script>
                )}
            </head>
            <body>
                <NextIntlClientProvider>
                <SignedInProvider signedIn={signedIn}>
                <DayjsLocaleProvider>
                <NextTopLoader color="#f48fb1" showSpinner={false} />
                <ThemeProvider
                    attribute="class"
                    defaultTheme="system"
                    enableSystem
                    disableTransitionOnChange
                >
                    <SakuraBackground />
                    <CommunityServerProvider promiseCommunities={communities}>
                        <PostHogProvider>
                            <div id="root">
                                <div className="body-before-footer">
                                    <AnnouncementsContainer />
                                    <Suspense fallback={null}>
                                        <DonorBanner bannerPromise={donorBanner} />
                                    </Suspense>
                                    {children}
                                </div>
                            </div>
                            <NotificationBannerLoader userPromise={user} />
                            <Suspense fallback={null}>
                                <SteamProfileRefresher userPromise={user} />
                            </Suspense>
                            <Toaster />
                        </PostHogProvider>
                    </CommunityServerProvider>
                </ThemeProvider>
                </DayjsLocaleProvider>
                </SignedInProvider>
                </NextIntlClientProvider>
            </body>
        </html>
    )
}