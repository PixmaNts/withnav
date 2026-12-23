import { useLayoutEffect, useRef, useState, type ReactNode } from "react"
import { cn } from "cn"
import { More } from "../ui"
import type { ChartBlock, Scalar, State, Zone } from "./read"
import { Touch } from "./display"
import { number, typo, words } from "./values"

/**
 * Quantities compared or followed. The series take these colours in order: the accent, then the one that stays far
 * from it in the four palettes (Nord's first two blues are nearly the same).
 */
const COLOURS = ["var(--chart-1)", "var(--chart-3)", "var(--chart-4)", "var(--chart-2)"]
/** And a second sign, for who does not tell the colours apart: the height of a bar, the stroke of a line. */
const BAR = ["h-2", "h-1.5", "h-1", "h-1"]
const DASH = [undefined, undefined, "6 3", "2 3"]

const ZONE: Record<State, string> = { ok: "var(--wn-gr)", warn: "var(--wn-or)", bad: "var(--wn-rd)", info: "var(--wn-bl)", off: "var(--muted-foreground)" }
const zoneColour = (zone: Zone) => ZONE[zone.state ?? "off"]
const zoneFr = (zone: Zone, unit?: string) =>
  zone.from !== undefined && zone.to !== undefined ? `de ${number(zone.from, unit)} à ${number(zone.to, unit)}`
    : zone.from !== undefined ? `à partir de ${number(zone.from, unit)}` : `jusqu’à ${number(zone.to!, unit)}`

const at = (x: Scalar) => (typeof x === "number" ? number(x) : words(x))

export function Chart({ chart, values }: { chart: ChartBlock; values: ReactNode }) {
  return (
    <>
      <Legend chart={chart} />
      {chart.kind === "bar" ? <Bars chart={chart} /> : <><Line chart={chart} /><More label="Les valeurs" className="mt-1" open={!!chart.open}>{values}</More></>}
    </>
  )
}

function Legend({ chart: { series, kind, goal, zone, unit } }: { chart: ChartBlock }) {
  if (series.length < 2 && !goal && !zone) return null
  const entry = "inline-flex items-center gap-1.5"
  return (
    <p className="m-0 mb-2 flex flex-wrap gap-x-4 gap-y-0.5 text-meta text-muted-foreground">
      {series.length > 1 && series.map((s, k) => (
        <span key={k} className={entry}>
          {kind === "bar" ? <span aria-hidden className={cn("w-3 rounded-sm", BAR[k])} style={{ background: COLOURS[k] }} />
            : <svg aria-hidden width="18" height="4"><line x2="18" y1="2" y2="2" stroke={COLOURS[k]} strokeWidth={k ? 1.75 : 2.5} strokeDasharray={DASH[k]} /></svg>}
          {typo(s.name)}
        </span>
      ))}
      {goal && <span className={entry}><span aria-hidden className={cn("border-foreground", kind === "bar" ? "h-3 border-l-2" : "w-4 border-t-2 border-dashed")} />{typo(goal.label)} : {number(goal.value, unit)}</span>}
      {zone && <span className={entry}><span aria-hidden className="size-3 rounded-sm" style={{ background: zoneColour(zone), opacity: 0.25 }} />{typo(zone.label)} : {zoneFr(zone, unit)}</span>}
    </p>
  )
}

function Bars({ chart: { x, series, unit, goal, zone, open } }: { chart: ChartBlock }) {
  const known = [...series.flatMap((s) => s.y).filter((y) => y !== null), ...(goal ? [goal.value] : [])]
  const low = Math.min(0, ...known), high = Math.max(0, ...known), span = high - low || 1
  const said = series.map((s) => x.map((_, i) => (s.y[i] === null || s.y[i] === undefined ? "—" : number(s.y[i]!, unit))))
  // Each series keeps its column, whatever the length of its figures.
  const column = said.map((texts) => `${Math.max(...texts.map((t) => t.length))}ch`)
  const place = (v: number) => 100 * (Math.min(high, Math.max(low, v)) - low) / span
  return (
    <ul role="list" className="m-0 flex list-none flex-col gap-2 p-0">
      {x.map((name, i) => (
        <li key={i} className="flex flex-col gap-1">
          <span className="flex flex-wrap items-baseline justify-between gap-x-3">
            <span className="min-w-0 [overflow-wrap:anywhere]"><Touch open={open?.[i]}>{typo(at(name))}</Touch></span>
            <span className="ml-auto flex flex-wrap justify-end gap-x-3">
              {series.map((s, k) => (
                <span key={k} className={cn("num text-right", k ? "text-muted-foreground" : "font-medium")} style={{ minWidth: column[k] }}>
                  {series.length > 1 && <span className="sr-only">{s.name} : </span>}{said[k][i]}
                </span>
              ))}
            </span>
          </span>
          <span aria-hidden className="relative flex flex-col gap-0.5 py-0.5">
            {zone && <span className="absolute inset-y-0 rounded-sm" style={{ left: `${place(zone.from ?? low)}%`, right: `${100 - place(zone.to ?? high)}%`, background: zoneColour(zone), opacity: 0.18 }} />}
            {series.map((s, k) => {
              const y = s.y[i]
              if (y === null || y === undefined) return <span key={k} className={BAR[k]} />
              const from = place(Math.min(0, y)), to = place(Math.max(0, y))
              return <span key={k} className={cn("relative rounded-full", BAR[k])} style={{ marginLeft: `${from}%`, width: `max(2px, ${to - from}%)`, background: COLOURS[k] }} />
            })}
            {goal && <span className="absolute -inset-y-0.5 w-0.5 -translate-x-1/2 bg-foreground" style={{ left: `${place(goal.value)}%` }} />}
          </span>
        </li>
      ))}
    </ul>
  )
}

/** About `count` round values from `low` to `high`, both included. */
function ticks(low: number, high: number, count = 3): number[] {
  const rough = (high - low) / count || 1
  const power = 10 ** Math.floor(Math.log10(rough))
  const step = [1, 2, 2.5, 5, 10].map((n) => n * power).find((n) => n >= rough)!
  const first = Math.floor(low / step), last = Math.ceil(high / step)
  // Counted, not added up: 0.1 three times is not 0.3.
  return Array.from({ length: Math.max(1, last - first) + 1 }, (_, i) => Number(((first + i) * step).toPrecision(12)))
}

/** Where each `x` stands: by its own distance when they are numbers or days in order, else evenly. */
function spread(x: Scalar[]): number[] {
  const own = x.map((v) => (typeof v === "number" ? v : /^\d{4}-\d\d-\d\d/.test(v) ? Date.parse(v) : v.trim() === "" ? NaN : Number(v)))
  const ordered = own.every((v, i) => Number.isFinite(v) && (i === 0 || v > own[i - 1]))
  const span = own[own.length - 1] - own[0]
  return x.map((_, i) => (ordered && span > 0 ? (own[i] - own[0]) / span : x.length > 1 ? i / (x.length - 1) : 0.5))
}

const HEIGHT = 180, TOP = 8, BOTTOM = 22, CHAR = 6.4

function Line({ chart }: { chart: ChartBlock }) {
  const { x, series, unit, goal, zone, label } = chart
  const box = useRef<HTMLDivElement>(null)
  const [width, setWidth] = useState(600)
  useLayoutEffect(() => {
    const observer = new ResizeObserver(([entry]) => setWidth(Math.max(200, entry.contentRect.width)))
    observer.observe(box.current!)
    return () => observer.disconnect()
  }, [])
  const known = series.flatMap((s) => s.y).filter((y) => y !== null)
  const all = [...known, ...(goal ? [goal.value] : [])]
  const least = Math.min(...all), most = Math.max(...all)
  // From zero, unless every value is far from it: a temperature or a weight would be a flat line.
  const levels = ticks(least > 0 && least < most / 2 ? 0 : least, most < 0 && most > least / 2 ? 0 : most)
  const [low, high] = [levels[0], levels[levels.length - 1]]
  const scale = levels.map((v) => number(v, unit))
  const lastOf = series.map((s) => s.y.findLastIndex((y) => y !== null && y !== undefined))
  const ends = series.map((s, k) => (lastOf[k] < 0 ? "" : number(s.y[lastOf[k]]!, unit)))
  const left = Math.max(...scale.map((t) => t.length)) * CHAR + 8, right = Math.max(...ends.map((t) => t.length)) * CHAR + 14
  const places = spread(x)
  const X = (i: number) => left + places[i] * (width - left - right)
  const Y = (v: number) => TOP + (HEIGHT - TOP - BOTTOM) * (1 - (Math.min(high, Math.max(low, v)) - low) / (high - low))
  // A label is written only where the one before leaves it room; the first and the last always are.
  const names = x.map(at)
  const written = new Set<number>([0])
  const lastName = names.length - 1
  let edge = X(0) + names[0].length * CHAR
  for (let i = 1; i < lastName; i++) {
    const half = names[i].length * CHAR / 2
    if (X(i) - half > edge + 8 && X(i) + half < X(lastName) - names[lastName].length * CHAR / 2 - 8) { written.add(i); edge = X(i) + half }
  }
  written.add(lastName)
  // Two series that end close together: their figures are kept one line apart.
  const heights = series.map((s, k) => (lastOf[k] < 0 ? 0 : Y(s.y[lastOf[k]]!)))
  for (const [n, k] of [...heights.keys()].sort((a, b) => heights[a] - heights[b]).entries()) {
    const above = [...heights.keys()].sort((a, b) => heights[a] - heights[b])[n - 1]
    if (above !== undefined && heights[k] - heights[above] < 13) heights[k] = heights[above] + 13
  }
  return (
    <div ref={box} className="min-w-0">
      <svg width={width} height={HEIGHT} role="img" aria-label={`${label ? `${label}. ` : ""}${series.map((s) => told(s.name, s.y, x, unit)).join(" ; ")}`} className="block max-w-full text-muted-foreground">
        {zone && <rect x={left} width={width - left - right} y={Y(zone.to ?? high)} height={Math.max(0, Y(zone.from ?? low) - Y(zone.to ?? high))} fill={zoneColour(zone)} opacity="0.16" />}
        {levels.map((v, i) => <g key={v}><line x1={left} x2={width - right} y1={Y(v)} y2={Y(v)} stroke="var(--border)" /><text x={left - 6} y={Y(v) + 4} textAnchor="end" fill="currentColor" fontSize="11">{scale[i]}</text></g>)}
        {names.map((name, i) => written.has(i) && <text key={i} x={X(i)} y={HEIGHT - 4} textAnchor={i === 0 ? "start" : "middle"} fill="currentColor" fontSize="11">{name}</text>)}
        {goal && <line x1={left} x2={width - right} y1={Y(goal.value)} y2={Y(goal.value)} stroke="var(--foreground)" strokeWidth="1.5" strokeDasharray="5 4" />}
        {series.map((s, k) => (
          <g key={k} data-series={k}>
            <path d={stroke(s.y, X, Y)} fill="none" stroke={COLOURS[k]} strokeWidth={k ? 1.75 : 2.5} strokeDasharray={DASH[k]} strokeLinejoin="round" strokeLinecap="round" />
            {s.y.map((y, i) => y !== null && (x.length <= 31 || alone(s.y, i)) && <circle key={i} cx={X(i)} cy={Y(y)} r={k ? 2 : 3} fill={COLOURS[k]}><title>{`${s.name}, ${names[i]} : ${number(y, unit)}`}</title></circle>)}
            {lastOf[k] >= 0 && <text x={X(lastOf[k]) + 8} y={heights[k] + 4} fill="var(--foreground)" fontSize="11.5" fontWeight={k ? 400 : 600}>{ends[k]}</text>}
          </g>
        ))}
      </svg>
    </div>
  )
}

const alone = (y: (number | null)[], i: number) => (y[i - 1] ?? null) === null && (y[i + 1] ?? null) === null

/** The path of a series, lifted over each missing value. */
const stroke = (ys: (number | null)[], X: (i: number) => number, Y: (v: number) => number) =>
  ys.map((y, i) => (y === null ? "" : `${(ys[i - 1] ?? null) === null ? "M" : "L"}${X(i).toFixed(1)} ${Y(y).toFixed(1)}`)).join("")

/** A curve in words, as Telegram's text gives it (`curve` in `display/text.rs`). */
function told(name: string, ys: (number | null)[], x: Scalar[], unit?: string) {
  const known = ys.flatMap((y, i) => (y === null ? [] : [{ y, i }]))
  if (!known.length) return `${name} : —`
  const say = ({ y, i }: { y: number; i: number }) => `${number(y, unit)} (${at(x[i])})`
  const low = known.reduce((a, b) => (b.y < a.y ? b : a)), high = known.reduce((a, b) => (b.y >= a.y ? b : a))
  return `${name} : ${say(known[0])}, puis ${say(known[known.length - 1])} ; de ${say(low)} à ${say(high)}`
}
