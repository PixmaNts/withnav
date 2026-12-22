import { cn } from "cn"

/**
 * Bosco's mark: a bosun's call held upright, which draws a « b ». The tube takes the theme's text colour and the ball
 * its accent, so it follows the four palettes, light and dark. Under 24 px the ball is solid and the tube thicker, so
 * the shape still reads in a bar or a tab. Decorative: the name is written next to it.
 */
export function Mark({ size, className }: { size: number; className?: string }) {
  const small = size < 24
  return (
    <svg viewBox="0 0 64 64" width={size} height={size} aria-hidden="true" data-mark={small ? "small" : "full"}
      className={cn("shrink-0 text-foreground", className)} fill="none">
      {small ? <>
        <path d="M11 8 C18.5 9 20 15 20 22 V38 A20 20 0 0 0 40 58" stroke="currentColor" strokeWidth="8.5" strokeLinecap="round" />
        <circle cx="40" cy="38" r="8.8" stroke="var(--wn-at)" strokeWidth="8.4" />
      </> : <>
        <path d="M13 7 C20 8 21.5 14 21.5 21 V39 A19 19 0 0 0 40.5 58" stroke="currentColor" strokeWidth="6" strokeLinecap="round" />
        <circle cx="40.5" cy="39" r="11.2" stroke="var(--wn-at)" strokeWidth="5.2" />
        <circle cx="40.5" cy="39" r="3.8" fill="var(--wn-at)" />
      </>}
    </svg>
  )
}

/** The mark and the name, as the nav bar, the phone header and the first run show them. */
export function Brand() {
  return <span className="flex items-center gap-2"><Mark size={20} /><span className="font-heading font-semibold tracking-tight">Bosco</span></span>
}
