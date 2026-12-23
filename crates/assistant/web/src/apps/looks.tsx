import { AirplaneIcon, BarbellIcon, BellIcon, BookOpenIcon, CalendarBlankIcon, CarIcon, ChartBarIcon, CodeIcon, CurrencyEurIcon, EnvelopeIcon, FilmSlateIcon, ForkKnifeIcon, GameControllerIcon, HardDrivesIcon, HeartbeatIcon, HeartIcon, HouseIcon, KeyIcon, LightbulbIcon, MusicNotesIcon, NewspaperIcon, PackageIcon, PawPrintIcon, PlantIcon, ShoppingCartIcon, SquaresFourIcon, StarIcon, WrenchIcon, type Icon } from "@phosphor-icons/react"
import { cn } from "cn"

/**
 * The closed sets a page of the owner's bar is drawn from, as `assistant_core::extension::look` names them. The colours
 * are the palettes' own role colours, readable on their surfaces in both modes.
 */
export const ICONS: Record<string, { icon: Icon; label: string }> = {
  apps: { icon: SquaresFourIcon, label: "Tuiles" }, chart: { icon: ChartBarIcon, label: "Graphique" }, money: { icon: CurrencyEurIcon, label: "Argent" },
  cart: { icon: ShoppingCartIcon, label: "Panier" }, home: { icon: HouseIcon, label: "Maison" }, garden: { icon: PlantIcon, label: "Plante" },
  health: { icon: HeartbeatIcon, label: "Santé" }, sport: { icon: BarbellIcon, label: "Sport" }, book: { icon: BookOpenIcon, label: "Livre" },
  news: { icon: NewspaperIcon, label: "Journal" }, code: { icon: CodeIcon, label: "Code" }, server: { icon: HardDrivesIcon, label: "Serveur" },
  package: { icon: PackageIcon, label: "Colis" }, calendar: { icon: CalendarBlankIcon, label: "Calendrier" }, mail: { icon: EnvelopeIcon, label: "Courrier" },
  car: { icon: CarIcon, label: "Voiture" }, travel: { icon: AirplaneIcon, label: "Voyage" }, food: { icon: ForkKnifeIcon, label: "Repas" },
  music: { icon: MusicNotesIcon, label: "Musique" }, film: { icon: FilmSlateIcon, label: "Film" }, game: { icon: GameControllerIcon, label: "Jeu" },
  heart: { icon: HeartIcon, label: "Cœur" }, star: { icon: StarIcon, label: "Étoile" }, bell: { icon: BellIcon, label: "Cloche" },
  key: { icon: KeyIcon, label: "Clé" }, tool: { icon: WrenchIcon, label: "Outil" }, idea: { icon: LightbulbIcon, label: "Idée" },
  pet: { icon: PawPrintIcon, label: "Animal" },
}

export const COLORS: Record<string, { value: string; label: string }> = {
  blue: { value: "var(--nav)", label: "Bleu" }, gold: { value: "var(--lux)", label: "Or" }, red: { value: "var(--mou)", label: "Brique" },
  green: { value: "var(--vig)", label: "Vert" }, purple: { value: "var(--car)", label: "Violet" }, indigo: { value: "var(--son)", label: "Indigo" },
}

export type Look = { icon?: string; color?: string }

const SIZES = { sm: ["size-6 rounded-md", "size-4"], md: ["size-8 rounded-lg", "size-5"], lg: ["size-14 rounded-2xl", "size-7"] } as const

/** The square an application is recognised by. Its name is always written or said beside it. */
export function Chip({ look, fallback: Fallback = SquaresFourIcon, size = "sm", className }: { look: Look; fallback?: Icon; size?: keyof typeof SIZES; className?: string }) {
  const Drawn = (look.icon && ICONS[look.icon]?.icon) || Fallback
  const color = (look.color && COLORS[look.color]?.value) || "var(--muted-foreground)"
  const [box, glyph] = SIZES[size]
  return (
    <span aria-hidden data-icon={look.icon ?? ""} data-color={look.color ?? ""} className={cn("grid shrink-0 place-items-center", box, className)}
      style={{ color, background: `color-mix(in srgb, ${color} 14%, transparent)` }}>
      <Drawn className={glyph} weight="duotone" />
    </span>
  )
}
