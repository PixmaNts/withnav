import { PaletteIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Popover, PopoverContent, PopoverTitle, PopoverTrigger } from "@/components/ui/popover"
import { Seg } from "@/components/seg"
import { FAMILIES, MODES, resolve, setTheme, useTheme, type Family, type Mode } from "./theme"
import { NAV_POSITIONS, setLayout, useLayout, type NavPos } from "./engine/layout"

/**
 * The theme picker: a button in the sidebar's footer (and in the narrow-screen header) opening a small panel with the
 * palette and the mode, each a segmented choice. A swatch per palette shows its accent in the current light or dark
 * side, drawn by the palette's own CSS variables rather than copied colours. With `layout` (wide screens), the same
 * panel places the nav (top, left, right, bottom) and turns the docked chat on or off, kept in this browser.
 */
export function ThemePicker({ compact, side = "top", layout }: { compact?: boolean; side?: "top" | "bottom" | "left" | "right"; layout?: boolean }) {
  const choice = useTheme()
  const { dark } = resolve(choice)
  const familyLabel = FAMILIES.find((f) => f.id === choice.family)!.label
  const modeLabel = MODES.find((m) => m.id === choice.mode)!.label
  return (
    <Popover>
      <PopoverTrigger render={
        <Button variant="ghost" size="sm" data-action="theme-open" aria-label={`Thème : ${familyLabel}, ${modeLabel}`}
          className={compact ? undefined : "w-full justify-start"} />
      }>
        <PaletteIcon aria-hidden />{!compact && <span>Thème · {familyLabel}</span>}
      </PopoverTrigger>
      <PopoverContent side={side} align={compact ? "end" : "start"} data-section="theme-picker" className="flex w-[min(20rem,calc(100vw-1rem))] flex-col gap-3">
        <PopoverTitle className="font-semibold">Thème</PopoverTitle>
        <div className="flex flex-col gap-1.5" data-section="theme-family">
          <span className="text-meta text-muted-foreground">Palette</span>
          <Seg<Family> label="Palette" value={choice.family} onChange={(family) => setTheme({ family })} size="md"
            options={FAMILIES.map((f) => ({
              value: f.id,
              label: <><span aria-hidden data-theme={`${f.id}-${dark ? "dark" : "light"}`} className="size-3 rounded-full border border-foreground/20" style={{ background: "var(--wn-ac)" }} />{f.label}</>,
            }))} />
        </div>
        <div className="flex flex-col gap-1.5" data-section="theme-mode">
          <span className="text-meta text-muted-foreground">Mode</span>
          <Seg<Mode> label="Mode" value={choice.mode} onChange={(mode) => setTheme({ mode })} size="md"
            options={MODES.map((m) => ({ value: m.id, label: m.label }))} />
          <p className="m-0 text-meta text-muted-foreground">{choice.mode === "system" ? "Suit le réglage clair ou sombre de votre appareil." : "Clair ou sombre quel que soit l’appareil ; gardé dans ce navigateur."}</p>
        </div>
        {layout && <LayoutChoices />}
      </PopoverContent>
    </Popover>
  )
}

/** Where the nav sits and whether the conversation stays beside the screens. */
function LayoutChoices() {
  const l = useLayout()
  return (
    <>
      <div className="flex flex-col gap-1.5 border-t pt-3" data-section="layout-nav">
        <span className="text-meta text-muted-foreground">Barre de navigation</span>
        <Seg<NavPos> label="Barre de navigation" value={l.nav} onChange={(nav) => setLayout({ nav })} size="md"
          options={NAV_POSITIONS.map((p) => ({ value: p.id, label: p.label }))} />
      </div>
      <div className="flex flex-col gap-1.5" data-section="layout-apps">
        <span className="text-meta text-muted-foreground">Barre des applications</span>
        <Seg<"left" | "top"> label="Barre des applications" value={l.apps ?? "left"} onChange={(v) => setLayout({ apps: v === "top" ? "top" : undefined })} size="md"
          options={[{ value: "left", label: "Colonne à gauche" }, { value: "top", label: "En haut" }]} />
      </div>
      <div className="flex flex-col gap-1.5" data-section="layout-dock">
        <span className="text-meta text-muted-foreground">Chat à côté</span>
        <Seg<"on" | "off"> label="Chat à côté" value={l.dock ? "on" : "off"} onChange={(v) => setLayout({ dock: v === "on" })} size="md"
          options={[{ value: "on", label: "Affiché" }, { value: "off", label: "Masqué" }]} />
        <p className="m-0 text-meta text-muted-foreground">La conversation reste ouverte à côté de chaque écran ; gardé dans ce navigateur. Sur téléphone, les onglets restent en bas.</p>
      </div>
    </>
  )
}
