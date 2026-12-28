import { isObject } from "../json"

/** A display as the page draws it. The engine has already refused what the format does not hold (`bosco_core::display::read`). */
export type State = "ok" | "warn" | "bad" | "info" | "off"
export type Scalar = number | string
export type Item = { title: string; text?: string; quote?: string; value?: Scalar; unit?: string; state?: State; state_text?: string; image?: string; url?: string; group?: string; do?: Press[]; open?: Open }
/** A touch that shows another view of the same app. */
export type With = Record<string, unknown>
export type Open = { view: string; with: With }
export type Field = { name: string; label: string; kind: string; choices: string[]; optional: boolean }
/** A button of an app's view: one of its tools with the inputs still to ask, or a task to add, which has no words but Bosco's. */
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

/** A web address, or nothing: one with a name before its site would lead elsewhere than it reads. */
const address = (v?: string) => {
  if (!v || !/^https?:\/\//i.test(v) || !URL.canParse(v)) return undefined
  const url = new URL(v)
  return url.username || url.password ? undefined : url.href
}
const opener = (o?: Open | null): Open | null => o ? { ...o, with: o.with ?? {} } : null

export const fieldOf = (f: unknown): Field => {
  const raw = f as Field
  return { ...raw, label: raw.label ?? raw.name, choices: raw.choices ?? [], optional: raw.optional ?? false }
}
const press = (p: Press): Press => ({ ...p, with: p.with ?? {}, asks: (p.asks ?? []).map(fieldOf) })
const item = (it: Item): Item => ({
  ...it, url: address(it.url), ...(it.do?.length ? { do: it.do.map(press) } : {}), ...(it.open ? { open: opener(it.open)! } : {}),
})
const opens = (all?: (Open | null)[]) => all?.map(opener)

function block(raw: Block): Block {
  if (raw.type === "list") return { ...raw, numbered: raw.numbered ?? false, items: raw.items.map(item) }
  if (raw.type === "table" || raw.type === "chart") return { ...raw, open: opens(raw.open) }
  return raw
}

export function displayOf(v: unknown): DisplayData | undefined {
  if (!isObject(v)) return undefined
  const raw = v as unknown as DisplayData
  return { title: raw.title ?? "", summary: raw.summary ?? "", blocks: (raw.blocks ?? []).map(block), ...(raw.do?.length ? { do: raw.do.map(press) } : {}) }
}

/**
 * A display as an answer carries it: who composed it with which model, and for each block the tool whose answer Bosco
 * took its figures from, or null when the model wrote them. A block nothing is said of counts as written.
 */
export type Answer = { display: DisplayData; reads: (string | null)[]; author: string; model: string; at: string }
export function answerOf(v: unknown): Answer | undefined {
  if (!isObject(v)) return undefined
  const raw = v as unknown as Answer
  const display = displayOf(raw.display)
  return display && { display, reads: raw.reads ?? [], author: raw.author ?? "", model: raw.model ?? "", at: raw.at ?? "" }
}
