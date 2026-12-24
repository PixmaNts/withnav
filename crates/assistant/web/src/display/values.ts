import { ownerZone } from "../engine/owner-zone"

/**
 * Figures, days and instants as they are read in French. `assistant-core`'s `display/words.rs` writes them the same
 * way for Telegram; its `values.json` holds the cases both are tested on.
 */
const HARD = "\u00a0", THIN = "\u202f"

/**
 * Rounded to the nearest from the exact value held, a tie to the even digit, as Rust does: `Intl` rounds 1.125 up
 * and the two would show different cents. A value that is not zero is never written as zero.
 */
export function number(value: number, unit?: string): string {
  if (unit === "h") return hours(value)
  if (unit === "€" || unit === "EUR") return `${decimal(value, Number.isInteger(value) ? 0 : 2, true)}${HARD}€`
  // Without a unit, a number of four digits may be a year.
  return unit ? `${plain(value, true)}${HARD}${unit}` : plain(value, Math.abs(value) >= 10_000)
}

function plain(value: number, grouped: boolean) {
  const text = decimal(value, Math.abs(value) >= 0.01 ? 3 : 6, grouped)
  return text.includes(",") ? text.replace(/,?0+$/, "") : text
}

/** `value`, which is not negative, with exactly `places` decimals and a point. */
function fixed(value: number, places: number): string {
  // A hundred digits write any double of the format exactly, or far finer than what is kept.
  const [whole, part] = value.toFixed(100).split(".")
  const kept = BigInt(whole + part.slice(0, places)), rest = part.slice(places)
  const up = rest[0] > "5" || (rest[0] === "5" && (/[1-9]/.test(rest.slice(1)) || kept % 2n === 1n))
  const digits = (kept + (up ? 1n : 0n)).toString().padStart(places + 1, "0")
  return places ? `${digits.slice(0, -places)}.${digits.slice(-places)}` : digits
}

/** The most decimals given to a small value before it is only said to be smaller. */
const FINEST = 12

function decimal(value: number, places: number, grouped: boolean): string {
  const size = Math.abs(value)
  let text = fixed(size, places)
  // As many decimals as it takes for a value that is not zero to show.
  while (size > 0 && !/[1-9]/.test(text)) {
    if (places >= FINEST) return `${value < 0 ? "> -" : "< "}0,${"0".repeat(FINEST - 1)}1`
    text = fixed(size, ++places)
  }
  const [whole, part] = text.split(".")
  return `${value < 0 ? "-" : ""}${grouped ? whole.replace(/\B(?=(\d{3})+$)/g, THIN) : whole}${part ? `,${part}` : ""}`
}

/** A duration in hours, in hours and minutes: nobody reads « 7,18 h ». */
function hours(value: number) {
  const minutes = Math.round(Math.abs(value) * 60)
  if (!minutes && value) return `${value < 0 ? "> -" : "< "}1${HARD}min`
  const whole = Math.floor(minutes / 60), rest = minutes % 60
  const sign = value < 0 ? "-" : ""
  if (!whole && rest) return `${sign}${rest}${HARD}min`
  return `${sign}${plain(whole, true)}${HARD}h${rest ? `${HARD}${String(rest).padStart(2, "0")}` : ""}`
}

/** A month alone, in the years an owner lives in: a reference such as « 1212-12 » stays one. */
const MONTH = /^(19|20)\d\d-(0[1-9]|1[0-2])$/
const DAY = /^(\d{4})-(\d\d)-(\d\d)$/
const INSTANT = /^(\d{4}-\d\d-\d\d)[Tt]([01]\d|2[0-3]):[0-5]\d:[0-5]\d(\.\d+)?([Zz]|[+-]\d\d:\d\d)$/
/** The day `text` writes; a browser would read « 31 février » as another one. */
function dayOf(text: string): Date | null {
  const written = DAY.exec(text)
  if (!written) return null
  const d = new Date(`${text}T00:00:00Z`)
  return Number.isNaN(d.getTime()) || d.getUTCDate() !== Number(written[3]) ? null : d
}
const dayFr = (d: Date, timeZone: string) =>
  d.toLocaleDateString("fr-FR", { timeZone, day: "numeric", month: "long", year: "numeric" }).replace(/^1 /, "1er ")

/** `text`, or the month, day or instant it is when it is nothing else, on the owner's clock. */
export function words(text: string): string {
  const day = dayOf(text)
  if (day) return dayFr(day, "UTC")
  if (MONTH.test(text)) return new Date(`${text}-01T00:00:00Z`).toLocaleDateString("fr-FR", { timeZone: "UTC", month: "long", year: "numeric" })
  const instant = INSTANT.exec(text)
  if (instant && dayOf(instant[1])) {
    const d = new Date(text)
    if (!Number.isNaN(d.getTime()))
      return `${dayFr(d, ownerZone())} à ${d.toLocaleTimeString("fr-FR", { timeZone: ownerZone(), hour: "2-digit", minute: "2-digit" })}`
  }
  return text
}

/** `value` with every digit it holds (`exact_number` in `words.rs`): two offers must never read alike. */
export function exactNumber(value: number): string {
  const [mantissa, exponent] = String(Math.abs(value)).split("e")
  let text = mantissa
  // A browser writes a very small number with an exponent.
  if (exponent) text = `0.${"0".repeat(-Number(exponent) - 1)}${mantissa.replace(".", "")}`
  const [whole, part] = text.split(".")
  return `${value < 0 ? "-" : ""}${Math.abs(value) >= 10_000 ? whole.replace(/\B(?=(\d{3})+$)/g, THIN) : whole}${part ? `,${part}` : ""}`
}

/** `words`, an instant keeping its seconds and their fraction, and its offset in the hour a clock goes through twice. */
export function exactWords(text: string): string {
  const said = words(text), written = INSTANT.exec(text)
  if (!written || said === text) return said
  const at = new Date(text).getTime(), timeZone = ownerZone()
  const clock = (ms: number) => new Date(ms).toLocaleString("fr-FR", { timeZone, day: "numeric", month: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit" })
  const seconds = new Date(at).toLocaleString("fr-FR", { timeZone, second: "2-digit" }).padStart(2, "0")
  const fraction = (written[3] ?? "").slice(1).replace(/0+$/, "")
  const precise = seconds !== "00" || fraction ? `${said}:${seconds}${fraction ? `,${fraction}` : ""}` : said
  if (![-3_600_000, 3_600_000].some((hour) => clock(at + hour) === clock(at))) return precise
  const offset = new Intl.DateTimeFormat("fr-FR", { timeZone, timeZoneName: "longOffset" }).formatToParts(at).find((p) => p.type === "timeZoneName")
  return `${precise} (${offset?.value ?? ""})`
}

const TOOLS: Record<string, string> = {
  tasks_read: "vos tâches", workflows_read: "vos workflows", runs_read: "les passages de vos workflows", cards_read: "vos cartes",
  timers_read: "vos rappels", missions_read: "vos missions", read: "vos fichiers", grep: "vos fichiers", glob: "vos fichiers", fetch: "le web",
}
/** What a tool reads, for the owner; the tool `totals` of the server `budget` is « totals (budget) ». */
export function toolName(tool: string): string {
  const outside = /^mcp__(.+?)__(.+)$/.exec(tool)
  return TOOLS[tool] ?? (outside ? `${outside[2]} (${outside[1]})` : tool)
}

/** Who gave a block of an answer, as Telegram says it (`origin` in `words.rs`). `named`: the model chose its names. `unit`: it has a unit, always the model's. */
export function origin(read: string | null, named: boolean, unit: boolean): string {
  if (!read) return "donné par le modèle, non vérifié par Bosco"
  const given = named ? (unit ? " ; noms et unités donnés par le modèle" : " ; noms donnés par le modèle") : unit ? " ; unités données par le modèle" : ""
  return `${named ? "valeurs lues" : "valeurs et noms lus"} par Bosco : ${toolName(read)}${given}`
}

/** An author types plain spaces; in French a sign never leaves its number, nor a colon its word. */
export const typo = (text: string) =>
  text.replace(/(\d) (?=[\d€%])/g, `$1${HARD}`).replace(/ (?=[:;!?»])/g, HARD).replace(/« /g, `«${HARD}`)

const HIDDEN = /[\u0000-\u0009\u000b-\u001f\u007f-\u009f\u200b\u200e\u200f\u2028-\u202e\u2066-\u2069\ufeff]/g
/** `text` with each character that shows nothing or reorders its neighbours written out (`visible` in `words.rs`). */
export const visible = (text: string) => text.replace(HIDDEN, (c) => `⟨U+${c.charCodeAt(0).toString(16).toUpperCase().padStart(4, "0")}⟩`)
