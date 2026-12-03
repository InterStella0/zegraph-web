'use client'
import {useEffect, useRef, useState} from "react"
import { cn } from "components/lib/utils"
import {ADS_ENABLED, ADSENSE_AD_SLOT, ADSENSE_CLIENT_ID} from "utils/ads"

declare global {
  interface Window { adsbygoogle?: unknown[] }
}

// Reserved up front so the page does not jump when the ad arrives; responsive units are taller on phones.
const AD_HEIGHT = "min-h-[250px] sm:min-h-[90px]"
const VERTICAL_AD_HEIGHT = "min-h-[600px]"
// AdSense marks the <ins> as soon as its script takes the unit. Still unmarked by then, the script was
// blocked, so the reserved space is given back (a late ad still renders, just with a shift).
const BLOCKED_AFTER_MS = 5000

export function AdSpot({ className, vertical = false }: { className?: string, vertical?: boolean }) {
  const ref = useRef<HTMLModElement>(null)
  const [blocked, setBlocked] = useState(false)

  useEffect(() => {
    // AdSense marks a filled <ins> with data-adsbygoogle-status; pushing for it again throws.
    if (!ADS_ENABLED || !ref.current || ref.current.dataset.adsbygoogleStatus) return
    // Hidden at this screen width (CSS picks between the side rails and the inline spot); filling it would waste an impression.
    if (ref.current.offsetParent === null) return
    try {
      (window.adsbygoogle = window.adsbygoogle || []).push({})
    } catch {
      // Blocked by an ad blocker, or the unit was already filled.
    }
    const timer = setTimeout(() => setBlocked(!ref.current?.dataset.adsbygoogleStatus), BLOCKED_AFTER_MS)
    return () => clearTimeout(timer)
  }, [])

  if (!ADS_ENABLED) {
    return null
  }

  return (
    // An unfilled unit (no ad to show) collapses too.
    <div className={cn(
      "w-full overflow-hidden rounded-xl has-[ins[data-ad-status=unfilled]]:hidden",
      !blocked && (vertical ? VERTICAL_AD_HEIGHT : AD_HEIGHT),
      className,
    )}>
      <ins
        ref={ref}
        className="adsbygoogle"
        style={{ display: "block" }}
        data-ad-client={ADSENSE_CLIENT_ID}
        data-ad-slot={ADSENSE_AD_SLOT}
        data-ad-format={vertical ? "vertical" : "auto"}
        data-full-width-responsive={vertical ? "false" : "true"}
      />
    </div>
  )
}
