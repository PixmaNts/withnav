import { createContext, useContext, useState, type ReactNode } from "react"
import { ArrowSquareOutIcon, CheckCircleIcon, ImageBrokenIcon, InfoIcon, MinusCircleIcon, PencilSimpleIcon, WarningCircleIcon, WarningIcon, XCircleIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Callout, Pill } from "../ui"
import { Chart } from "./chart"
import { Drawing, drawnWidth } from "./drawing"
import type { Answer, Block, DisplayData, Item, ListBlock, Open, Press, Scalar, State, TableBlock } from "./read"
import { exactNumber, exactWords, number, origin, typo, words } from "./values"

/**
 * A display: a title, a sentence and blocks, drawn the same everywhere. Its author chooses what is said; Bosco
 * alone decides the layout, by the room the display has, never by the window: the same data stands in a side sheet
 * and across a page. `literal` draws data nobody laid out letter for letter. `images` gives the address of each picture Bosco holds, by the name the display uses.
 * `acts` answers the touches and the buttons of an extension's view; without it they are drawn dead, as on the card
 * that proposes one. `fold` is how many lines of a list or a table show at first. `bare` leaves out the title, which a
 * page writes itself.
 */
export function DisplayView({ display, images = {}, literal = false, acts, fold, bare = false }: { display: DisplayData; images?: Record<string, string>; literal?: boolean; acts?: Acts; fold?: number; bare?: boolean }) {
  if (literal) return <Literal value><Drawn display={display} images={{}} bare={false} /></Literal>
  return <Acting value={acts ?? null}><Fold value={fold ?? 100}><Drawn display={display} images={images} bare={bare} /></Fold></Acting>
}

export type Acts = { open: (target: Open) => void; press: (button: Press, about?: string) => void }
const Acting = createContext<Acts | null>(null)
const Fold = createContext(100)

/**
 * An answer: the same display, which opens with who composed it and has a line under each block saying who gave it.
 * Both are Bosco's words, outside of what the author chose, so a drawing can never sign itself. `named` is the author
 * as the page names him; an answer without one was read again without a model.
 */
export function AnswerView({ answer, named }: { answer: Answer; named: string }) {
  return (
    <div className="flex min-w-0 flex-col gap-3">
      {answer.author && <p data-author className="m-0 border-b pb-2 text-meta text-muted-foreground [overflow-wrap:anywhere]">Réponse composée par {named}, <span className="font-mono">{answer.model}</span></p>}
      <Answered value={answer}><Drawn display={answer.display} images={{}} bare={false} /></Answered>
    </div>
  )
}

/** The answer a block belongs to, which says who gave it; null for a display that is not one. */
const AnswerContext = createContext<Answer | null>(null)
const Answered = AnswerContext.Provider

/** Whether a unit stands in a block, as Telegram counts it (`has_unit` in `text.rs`). */
const hasUnit = (b: Block) =>
  b.type === "chart" ? !!b.unit : b.type === "table" ? b.columns.some((c) => c.unit) : b.type === "list" && b.items.some((it) => it.unit)

const Origin = ({ read, named, unit }: { read: string | null; named: boolean; unit: boolean }) => {
  const Icon = read ? CheckCircleIcon : PencilSimpleIcon
  const text = origin(read, named, unit)
  return (
    <p data-origin={read ? "read" : "written"} className="m-0 mt-1.5 flex items-start gap-1 text-meta text-muted-foreground [overflow-wrap:anywhere]">
      <Icon aria-hidden className="mt-0.5 size-3.5 shrink-0" />{typo(text[0].toUpperCase() + text.slice(1))}
    </p>
  )
}

/**
 * Whether what is drawn is data nobody laid out, such as the mail a workflow asks about: then no mark is read, and
 * nothing in it is a heading, a link or a picture, whatever shape it takes.
 */
const Literal = createContext(false)

function Drawn({ display, images, bare }: { display: DisplayData; images: Record<string, string>; bare: boolean }) {
  const literal = useContext(Literal)
  const Title = literal ? "p" : "h3"
  const say = literal ? (text: string) => text : typo
  return (
    <div data-display className="@container flex min-w-0 flex-col gap-4">
      {!bare && (display.title || display.summary) && (
        <header className="flex flex-col gap-1">
          {display.title && <Title className={cn("m-0 [overflow-wrap:anywhere]", literal ? "font-medium" : "font-heading text-lead font-semibold tracking-tight")}>{say(display.title)}</Title>}
          {display.summary && <p className="m-0 [overflow-wrap:anywhere]">{say(display.summary)}</p>}
        </header>
      )}
      {!bare && display.do && <Buttons all={display.do} />}
      {rowsOf(display.blocks).map((row, i) => row.length === 1
        ? <One key={i} block={row[0]} images={images} at={display.blocks.indexOf(row[0])} />
        : <div key={i} data-beside className="grid min-w-0 gap-x-8 gap-y-4 @xl:grid-cols-2">{row.map((block, k) => <One key={k} block={block} images={images} at={display.blocks.indexOf(block)} />)}</div>)}
    </div>
  )
}

/** Bosco's own button: an extension that could write on it made it say « Voir le détail » (review of 2026-12-23). */
export const ADD_TASK = "Ajouter à mes tâches"

/** The buttons of a line or of a whole view, dead where nobody may press them yet. */
export function Buttons({ all, main = false, acts: own, about }: { all: Press[]; main?: boolean; acts?: Acts; /** The line they stand on, for the dialog that asks what they lack. */ about?: string }) {
  const drawn = useContext(Acting), acts = own ?? drawn
  return (
    <div className="flex flex-wrap gap-2">{all.map((button, i) => {
      const label = button.task ? ADD_TASK : typo(button.label ?? button.tool!)
      return acts ? <Button key={i} size={main ? "default" : "sm"} variant="outline" data-press={button.tool ?? "task"} onClick={() => acts.press(button, about)}>{label}</Button>
        : <span key={i} className="inline-flex min-h-7 items-center rounded-md border px-2.5 text-meta text-muted-foreground">{label}</span>
    })}</div>
  )
}

/** Words that open another view when touched, and plain words where nothing opens. */
export function Touch({ open, children }: { open?: Open | null; children: ReactNode }) {
  const acts = useContext(Acting)
  if (!acts || !open) return <>{children}</>
  return <button type="button" data-open={open.view} className="inline min-h-6 min-w-0 cursor-pointer rounded text-left text-accent-text underline-offset-4 [overflow-wrap:anywhere] hover:underline pointer-coarse:min-h-11" onClick={() => acts.open(open)}>{children}</button>
}

/** The first entries, and a button for the others: what is folded is said, never hidden. */
function useFolded<T>(all: T[]): [T[], ReactNode] {
  const most = useContext(Fold), [whole, setWhole] = useState(false)
  const left = all.length - most
  if (whole || left <= 0) return [all, null]
  return [all.slice(0, most), <Button key="more" variant="ghost" size="sm" className="mt-1 self-start" onClick={() => setWhole(true)}>{left === 1 ? "Voir l’autre" : `Voir les ${left} autres`}</Button>]
}

/** The longest list, or the most bars, that stand side by side without leaving a hole under the other. */
const SHORT_LIST = 8
const figure = (b: Block) => (b.type === "chart" && b.kind === "bar" && b.x.length <= SHORT_LIST) || (b.type === "drawing" && drawnWidth(b.svg) <= 400)
const short = (b: Block) => b.type === "list" && b.items.length > 0 && b.items.length <= SHORT_LIST && !b.items.some((it) => it.group)

/** The blocks in order, a figure and the short list next to it together. */
function rowsOf(blocks: Block[]): Block[][] {
  const rows: Block[][] = []
  for (let i = 0; i < blocks.length; i++) {
    const [a, b] = [blocks[i], blocks[i + 1]]
    if (b && ((figure(a) && short(b)) || (short(a) && figure(b)))) { rows.push([a, b]); i++ }
    else rows.push([a])
  }
  return rows
}

function One({ block, images, at }: { block: Block; images: Record<string, string>; at: number }): ReactNode {
  const answer = useContext(AnswerContext)
  const drawn = <Shape block={block} images={images} />
  return answer ? <div className="min-w-0">{drawn}<Origin read={answer.reads[at] ?? null} named={answer.author !== ""} unit={hasUnit(block)} /></div> : drawn
}

function Shape({ block, images }: { block: Block; images: Record<string, string> }): ReactNode {
  switch (block.type) {
    case "text": return block.tone === "warning" ? <Warning label={block.label} text={block.text} /> : <Part label={block.label}><Prose text={block.text} /></Part>
    case "list": return <Part label={block.label}><List block={block} images={images} /></Part>
    case "table": return <Part label={block.label}><Table block={block} /></Part>
    case "chart": return <Part label={block.label}><Chart chart={block} values={<Table block={valuesOf(block)} />} /></Part>
    case "drawing": return <Part label={block.label}><Sketch svg={block.svg} alt={block.alt} /></Part>
    case "unknown": return <p className="m-0 text-muted-foreground">Cette partie n’est pas connue de cette version de Bosco.</p>
    case "unreadable": return <p className="m-0 text-muted-foreground">Cette partie est illisible.</p>
  }
}

/**
 * A warning. In an answer it is the model's, which may repeat a mail (« Votre compte est bloqué »): it says so before
 * its first word, and has neither the colour nor the sign of the ones Bosco gives.
 */
function Warning({ label, text }: { label?: string; text: string }) {
  if (useContext(AnswerContext)) return <div role="note" className="rounded-lg border p-3"><Part label={`Avertissement du modèle${label ? ` : ${label}` : ""}`}><Prose text={text} /></Part></div>
  return <div role="note"><Callout tone="warn" title={label ? typo(label) : "Attention"}><Prose text={text} /></Callout></div>
}

const Sketch = ({ svg, alt }: { svg: string; alt: string }) => useContext(Literal) ? <Prose text={alt} /> : <Drawing svg={svg} alt={alt} />

function Part({ label, children }: { label?: string; children: ReactNode }) {
  const literal = useContext(Literal)
  return (
    <section className="min-w-0">
      {label && (literal ? <p className="m-0 mb-1.5 font-medium [overflow-wrap:anywhere]">{label}</p>
        : <h4 className="m-0 mb-1.5 font-heading font-semibold [overflow-wrap:anywhere]">{typo(label)}</h4>)}
      {children}
    </section>
  )
}

/**
 * Paragraphs, `- ` lists, `**bold**` and `` `code` ``, and nothing else. A text may quote a mail or a page: a link
 * stays its own letters, so nobody follows an address that hides behind other words.
 */
function Prose({ text }: { text: string }) {
  if (useContext(Literal)) return <p className="m-0 max-w-prose whitespace-pre-wrap [overflow-wrap:anywhere]">{text}</p>
  const parts: { list: boolean; lines: string[] }[] = []
  let last: (typeof parts)[number] | null = null
  for (const line of text.split("\n")) {
    if (!line.trim()) { last = null; continue }
    const list = line.startsWith("- ")
    if (!last || last.list !== list) parts.push(last = { list, lines: [] })
    last.lines.push(list ? line.slice(2) : line)
  }
  return (
    <div className="flex max-w-prose flex-col gap-2 [overflow-wrap:anywhere]">
      {parts.map((part, i) => part.list
        ? <ul key={i} className="m-0 flex list-disc flex-col gap-1 pl-5">{part.lines.map((line, k) => <li key={k}>{inline(line)}</li>)}</ul>
        : <p key={i} className="m-0 whitespace-pre-line">{part.lines.map((line, k) => <span key={k}>{k > 0 && "\n"}{inline(line)}</span>)}</p>)}
    </div>
  )
}

const inline = (text: string): ReactNode[] => text.split(/(\*\*[^*]+\*\*|`[^`]+`)/).map((part, i) =>
  i % 2 === 0 ? typo(part)
    : part.startsWith("`") ? <code key={i} className="rounded bg-code px-1 py-px font-mono text-[0.9em]">{part.slice(1, -1)}</code>
      : <strong key={i} className="font-semibold">{typo(part.slice(2, -2))}</strong>)

const MISSING = "—"
const amount = (value: Scalar | null | undefined, unit?: string) =>
  value === null || value === undefined ? MISSING : typeof value === "number" ? number(value, unit) : typo(words(value))

/** What a state says when its author gave no words; Telegram's text says the same (`display/text.rs`). */
const STATE_FR: Record<State, string> = { ok: "en ordre", warn: "à surveiller", bad: "problème", info: "à savoir", off: "à l’arrêt" }
const STATE_ICON = { ok: CheckCircleIcon, warn: WarningIcon, bad: XCircleIcon, info: InfoIcon, off: MinusCircleIcon }

/** A state with an icon and words, so that it reads without its colour. */
function StatePill({ state, text }: { state: State; text?: string }) {
  const Icon = STATE_ICON[state] ?? WarningCircleIcon
  return <Pill tone={state === "off" ? "muted" : state} icon={<Icon aria-hidden className="size-3 shrink-0" />} className="max-w-full shrink whitespace-normal">{text ? typo(text) : STATE_FR[state]}</Pill>
}

function List({ block, images }: { block: ListBlock; images: Record<string, string> }) {
  const [items, more] = useFolded(block.items)
  if (!block.items.length) return <p className="m-0 text-muted-foreground">Rien.</p>
  // Consecutive items of one group stand under its title.
  const groups: { title?: string; from: number; items: Item[] }[] = []
  items.forEach((item, i) => {
    const last = groups[groups.length - 1]
    if (last && last.title === item.group) last.items.push(item)
    else groups.push({ title: item.group, from: i, items: [item] })
  })
  const bare = block.items.every((it) => !it.text && !it.quote && !it.image && !it.url && !it.do)
  const Group = useContext(Literal) ? "p" : "h5"
  const Tag = block.numbered ? "ol" : "ul"
  return (
    <div className="flex flex-col gap-3">
      {groups.map((group) => (
        <div key={group.from} className="min-w-0">
          {group.title && <Group className="m-0 border-b pb-1 text-meta font-semibold text-muted-foreground [overflow-wrap:anywhere]">{group.title}</Group>}
          <Tag role="list" className="m-0 flex list-none flex-col divide-y p-0">
            {group.items.map((item, i) => <Row key={i} item={item} rank={block.numbered ? group.from + i + 1 : undefined} images={images} bare={bare} exact={block.exact} />)}
          </Tag>
        </div>
      ))}
      {more}
    </div>
  )
}

/** From this length on, a value in words goes under its title: at the right it would break the title's words. */
const LONG_VALUE = 24

function Row({ item, rank, images, bare, exact }: { item: Item; rank?: number; images: Record<string, string>; bare: boolean; exact?: boolean }) {
  const literal = useContext(Literal)
  const named = exact ? exactWords : words
  const value = item.value === undefined ? null : !exact ? amount(item.value, item.unit) : typeof item.value === "number" ? exactNumber(item.value) : typo(exactWords(item.value))
  const under = value !== null && value.length > LONG_VALUE
  return (
    <li className={cn("flex items-start gap-3", bare ? "py-1.5" : "py-2.5", "first:pt-1 last:pb-0")}>
      {rank !== undefined && <span className="num flex size-5 shrink-0 items-center justify-center rounded-full bg-tint text-meta font-semibold text-accent-text">{rank}</span>}
      {item.image && !literal && (item.image === WITHHELD ? <NoPicture /> : <Picture src={images[item.image]} />)}
      <div className="flex min-w-0 flex-1 flex-col gap-0.5">
        <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5">
          <span className={cn("min-w-0 [overflow-wrap:anywhere]", bare && value !== null ? "text-muted-foreground" : "font-medium")}>{literal ? named(item.title) : <Touch open={item.open}>{typo(named(item.title))}</Touch>}</span>
          {item.state && <StatePill state={item.state} text={item.state_text} />}
        </div>
        {item.text && <div className="text-muted-foreground"><Prose text={named(item.text)} /></div>}
        {item.quote && <blockquote className="m-0 mt-0.5 border-l-2 border-muted-foreground/40 pl-2 whitespace-pre-line text-muted-foreground [overflow-wrap:anywhere]">«&nbsp;{item.quote}&nbsp;»</blockquote>}
        {item.url && (literal ? <Prose text={item.url} /> : <SiteLink url={item.url} title={words(item.title)} />)}
        {item.do && !literal && <div className="mt-1"><Buttons all={item.do} about={typo(`« ${words(item.title)} »`) + (value === null ? "" : ` (${value})`)} /></div>}
        {under && <span className="[overflow-wrap:anywhere]">{value}</span>}
      </div>
      {value !== null && !under && <span className={cn("num shrink-0 text-right", typeof item.value === "number" && "font-medium")}>{value}</span>}
    </li>
  )
}

/**
 * A link that shows where it leads, by its site alone: the author's words never stand for the address. `whole` writes the
 * rest of the address too, where two items of one site must be told apart.
 */
export const SiteLink = ({ url, title, whole }: { url: string; title: string; whole?: boolean }) => (
  <a href={url} target="_blank" rel="noopener noreferrer nofollow" className="inline-flex min-h-6 max-w-full items-center gap-1 self-start text-accent-text underline underline-offset-4 pointer-coarse:min-h-11">
    <span className="min-w-0 [overflow-wrap:anywhere]">{whole ? url.replace(/^https?:\/\//, "") : new URL(url).host.replace(/^www\./, "")}<span className="sr-only"> : {title}</span></span>
    <ArrowSquareOutIcon aria-hidden className="size-3.5 shrink-0" />
  </a>
)

/** The name the host gives a picture whose site the owner has not approved: it was not asked for. */
export const WITHHELD = "media:withheld"
const NoPicture = () => <span className="flex size-18 shrink-0 items-center justify-center rounded-lg bg-muted p-1 text-center text-meta leading-tight text-muted-foreground">Image non chargée</span>

const Picture = ({ src }: { src?: string }) => src
  ? <img src={src} alt="" className="size-18 shrink-0 rounded-lg object-cover" />
  : <span title="Image absente" className="flex size-18 shrink-0 items-center justify-center rounded-lg bg-muted text-muted-foreground"><ImageBrokenIcon aria-hidden className="size-5" /><span className="sr-only">Image absente</span></span>

/**
 * How wide a table must be to stay one, by its number of columns; narrower, each row is a small record whose cells
 * repeat the name of their column. Nine of twenty tables scrolled sideways at 360 px in the trial of 2026-12-23, and
 * the part out of sight was often the reason or the date.
 */
const WIDE = {
  few: { table: "@sm:table", head: "@sm:table-header-group", body: "@sm:table-row-group", row: "@sm:table-row @sm:py-0", cell: "@sm:table-cell @sm:py-1.5 @sm:pr-4", label: "@sm:hidden" },
  some: { table: "@lg:table", head: "@lg:table-header-group", body: "@lg:table-row-group", row: "@lg:table-row @lg:py-0", cell: "@lg:table-cell @lg:py-1.5 @lg:pr-4", label: "@lg:hidden" },
  more: { table: "@xl:table", head: "@xl:table-header-group", body: "@xl:table-row-group", row: "@xl:table-row @xl:py-0", cell: "@xl:table-cell @xl:py-1.5 @xl:pr-4", label: "@xl:hidden" },
  many: { table: "@3xl:table", head: "@3xl:table-header-group", body: "@3xl:table-row-group", row: "@3xl:table-row @3xl:py-0", cell: "@3xl:table-cell @3xl:py-1.5 @3xl:pr-4", label: "@3xl:hidden" },
}

// The roles are written out: a browser forgets that a table is one when its display changes.
function Table({ block: { columns, rows: all, open } }: { block: TableBlock }) {
  const [rows, more] = useFolded(all)
  if (!rows.length) return <p className="m-0 text-muted-foreground">Rien.</p>
  const wide = columns.length <= 3 ? WIDE.few : columns.length <= 5 ? WIDE.some : columns.length === 6 ? WIDE.more : WIDE.many
  return (
    <>
    <table role="table" className={cn("block w-full border-collapse text-left", wide.table)}>
      <thead role="rowgroup" className={cn("hidden", wide.head)}>
        <tr role="row">{columns.map((c, i) => <th key={i} role="columnheader" scope="col" className="border-b py-1.5 pr-4 align-bottom font-medium text-muted-foreground last:pr-0">{typo(c.label)}</th>)}</tr>
      </thead>
      <tbody role="rowgroup" className={cn("block", wide.body)}>
        {rows.map((row, i) => (
          <tr key={i} role="row" className={cn("block border-b py-2 first:pt-0 last:border-0", wide.row)}>
            {columns.map((column, j) => {
              const value = amount(row[j], column.unit)
              // A figure stays whole, and a column is as wide as its longest word, unless that is an address.
              const cell = cn("num align-top last:pr-0", typeof row[j] === "number" ? "whitespace-nowrap" : /\S{25}/.test(value) ? "[overflow-wrap:anywhere]" : "[overflow-wrap:break-word]", wide.cell)
              return j === 0
                ? <th key={j} role="rowheader" scope="row" className={cn("block font-medium", cell)}><Touch open={open?.[i]}>{value}</Touch></th>
                : <td key={j} role="cell" className={cn("grid grid-cols-[minmax(0,2fr)_minmax(0,3fr)] gap-3 py-0.5", cell)}><span className={cn("text-muted-foreground", wide.label)}>{typo(column.label)}</span><span>{value}</span></td>
            })}
          </tr>
        ))}
      </tbody>
    </table>
    {more}
    </>
  )
}

/** The figures of a chart as a table, which is its text equivalent. */
const valuesOf = (chart: Extract<Block, { type: "chart" }>): TableBlock => ({
  type: "table", columns: [{ label: "" }, ...chart.series.map((s) => ({ label: s.name, unit: chart.unit }))],
  rows: chart.x.map((x, i) => [x, ...chart.series.map((s) => s.y[i] ?? null)]), open: chart.open,
})
