/**
 * A display as the page draws it. The engine has already refused what the format does not hold
 * (`assistant_core::display::read`); this reading only makes sure that a page older than the engine draws what it
 * knows, and says so for the rest.
 */
export type State = "ok" | "warn" | "bad" | "info" | "off"
export type Scalar = number | string
export type Item = { title: string; text?: string; quote?: string; value?: Scalar; unit?: string; state?: State; state_text?: string; image?: string; url?: string; group?: string; do?: Press[]; open?: Open }
/** A touch that shows another view of the same extension. */
export type With = Record<string, unknown>
export type Open = { view: string; with: With }
export type Field = { name: string; label: string; kind: string; choices: string[]; optional: boolean }
/** A button of an extension's view: one of its tools with the inputs still to ask, or a task to add, which has no words but Bosco's. */
export type Press = { tool?: string; label?: string; with: With; asks: Field[]; task?: { title: string; due?: string } }
export type Column = { label: string; unit?: string }
export type Series = { name: string; y: (number | null)[] }
export type Goal = { value: number; label: string }
export type Zone = { from?: number; to?: number; label: string; state?: State }
export type ListBlock = { type: "list"; label?: string; numbered: boolean; exact?: boolean; items: Item[] }
export type TableBlock = { type: "table"; label?: string; columns: Column[]; rows: (Scalar | null)[][]; open?: (Open | null)[] }
export type ChartBlock = { type: "chart"; label?: string; kind: "bar" | "line"; unit?: string; x: Scalar[]; series: Series[]; goal?: Goal; zone?: Zone; open?: (Open | null)[] }
export type DrawingBlock = { type: "drawing"; label?: string; svg: string; alt: string }
export type Block =
  | { type: "text"; label?: string; text: string; tone?: "warning" }
  | ListBlock | TableBlock | ChartBlock | DrawingBlock
  | { type: "unknown" | "unreadable" }
export type DisplayData = { title: string; summary: string; blocks: Block[]; do?: Press[] }

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v)
const str = (v: unknown) => (typeof v === "string" ? v : undefined)
const num = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : undefined)
const scalar = (v: unknown) => num(v) ?? str(v)
const STATES: readonly string[] = ["ok", "warn", "bad", "info", "off"]
const state = (v: unknown) => (typeof v === "string" && STATES.includes(v) ? (v as State) : undefined)
/** A web address, or nothing: one with a name before its site would lead elsewhere than it reads. */
const address = (v: unknown) => {
  if (typeof v !== "string" || !/^https?:\/\//i.test(v) || !URL.canParse(v)) return undefined
  const url = new URL(v)
  return url.username || url.password ? undefined : url.href
}
/** `read` over a list; null when it is no list. An entry `read` cannot make out is left out. */
const each = <T,>(v: unknown, read: (entry: unknown) => T | null) =>
  Array.isArray(v) ? v.map(read).filter((entry): entry is T => entry !== null) : null

export function displayOf(v: unknown): DisplayData | undefined {
  if (!isObject(v) || !Array.isArray(v.blocks)) return undefined
  return { title: str(v.title) ?? "", summary: str(v.summary) ?? "", blocks: v.blocks.map(block), ...some("do", each(v.do, press)) }
}

/** A field that is there only when it holds something: most displays have no button. */
const some = <K extends string, T>(name: K, all: T[] | null) => (all?.length ? { [name]: all } as Record<K, T[]> : {})
const given = (v: unknown): With => (isObject(v) ? v : {})

function open(v: unknown): Open | null {
  return isObject(v) && typeof v.view === "string" ? { view: v.view, with: given(v.with) } : null
}
const opens = (v: unknown) => (Array.isArray(v) ? v.map(open) : null)

export function fieldOf(v: unknown): Field | null {
  if (!isObject(v) || typeof v.name !== "string" || typeof v.kind !== "string") return null
  return { name: v.name, label: str(v.label) ?? v.name, kind: v.kind, choices: each(v.choices, (c) => str(c) ?? null) ?? [], optional: v.optional === true }
}

function press(v: unknown): Press | null {
  if (!isObject(v)) return null
  const label = str(v.label), more = { with: given(v.with), asks: each(v.asks, fieldOf) ?? [] }
  if (typeof v.tool === "string") return { tool: v.tool, ...(label ? { label } : {}), ...more }
  const due = isObject(v.task) ? str(v.task.due) : undefined
  return isObject(v.task) && typeof v.task.title === "string" ? { task: { title: v.task.title, ...(due ? { due } : {}) }, ...more } : null
}

/**
 * A display as an answer carries it: who composed it with which model, and for each block the tool whose answer Bosco
 * took its figures from, or null when the model wrote them. A block nothing is said of counts as written.
 */
export type Answer = { display: DisplayData; reads: (string | null)[]; author: string; model: string; at: string }
export function answerOf(v: unknown): Answer | undefined {
  const display = isObject(v) ? displayOf(v.display) : undefined
  if (!isObject(v) || !display) return undefined
  const reads = Array.isArray(v.reads) ? v.reads : []
  return { display, reads: display.blocks.map((_, i) => str(reads[i]) ?? null), author: str(v.author) ?? "", model: str(v.model) ?? "", at: str(v.at) ?? "" }
}

function block(v: unknown): Block {
  if (!isObject(v)) return { type: "unreadable" }
  const label = str(v.label)
  switch (v.type) {
    case "text": return typeof v.text === "string" ? { type: "text", label, text: v.text, tone: v.tone === "warning" ? "warning" : undefined } : { type: "unreadable" }
    case "list": {
      const items = each(v.items, item)
      return items ? { type: "list", label, numbered: v.numbered === true, ...(v.exact === true ? { exact: true } : {}), items } : { type: "unreadable" }
    }
    case "table": {
      const columns = each(v.columns, (c) => (isObject(c) ? { label: str(c.label) ?? "", unit: str(c.unit) } : null))
      const rows = each(v.rows, (row) => (Array.isArray(row) ? row.map((cell) => scalar(cell) ?? null) : null))
      return columns?.length && rows ? { type: "table", label, columns, rows, ...some("open", opens(v.open)) } : { type: "unreadable" }
    }
    case "chart": return chart(v, label)
    case "drawing": return typeof v.svg === "string" && typeof v.alt === "string" ? { type: "drawing", label, svg: v.svg, alt: v.alt } : { type: "unreadable" }
    default: return { type: "unknown" }
  }
}

function item(v: unknown): Item | null {
  if (!isObject(v) || typeof v.title !== "string") return null
  return { title: v.title, text: str(v.text), quote: str(v.quote), value: scalar(v.value), unit: str(v.unit), state: state(v.state), state_text: str(v.state_text), image: str(v.image), url: address(v.url), group: str(v.group), ...some("do", each(v.do, press)), ...(open(v.open) ? { open: open(v.open)! } : {}) }
}

function chart(v: Record<string, unknown>, label?: string): Block {
  const x = each(v.x, (entry) => scalar(entry) ?? null)
  const series = each(v.series, (s): Series | null =>
    isObject(s) && Array.isArray(s.y) ? { name: str(s.name) ?? "", y: s.y.map((y) => num(y) ?? null) } : null)
  if (!x?.length || !series?.length || (v.kind !== "bar" && v.kind !== "line")) return { type: "unreadable" }
  const goal = isObject(v.goal) && num(v.goal.value) !== undefined ? { value: num(v.goal.value)!, label: str(v.goal.label) ?? "" } : undefined
  const zone = isObject(v.zone) ? { from: num(v.zone.from), to: num(v.zone.to), label: str(v.zone.label) ?? "", state: state(v.zone.state) } : undefined
  return { type: "chart", label, kind: v.kind, unit: str(v.unit), x, series, goal, zone: zone?.from === undefined && zone?.to === undefined ? undefined : zone, ...some("open", opens(v.open)) }
}
