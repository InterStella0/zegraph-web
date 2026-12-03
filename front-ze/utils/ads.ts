export const ADSENSE_CLIENT_ID = process.env.NEXT_PUBLIC_ADSENSE_CLIENT_ID
export const ADSENSE_AD_SLOT = process.env.NEXT_PUBLIC_ADSENSE_AD_SLOT

/** Ads are off unless NEXT_PUBLIC_AD_SHOW is set to something other than "false". */
export const ADS_SHOWN = !!process.env.NEXT_PUBLIC_AD_SHOW && process.env.NEXT_PUBLIC_AD_SHOW.toUpperCase() !== "FALSE"

/** Shown and configured, so the AdSense script loads and units render. */
export const ADS_ENABLED = ADS_SHOWN && !!ADSENSE_CLIENT_ID && !!ADSENSE_AD_SLOT
