export { cn } from "cn"

export function plural(n: number, one: string, many = `${one}s`) {
  return `${n} ${n === 1 ? one : many}`
}

// File names keep their start and their extension; the full value goes in a title or the detail view.
export function midTrunc(text: string, max = 48) {
  return text.length <= max ? text : `${text.slice(0, max - 15)}…${text.slice(-14)}`
}

export type Dataset = "demo" | "worst" | "empty"

// Worst case: plausible real values, swapped in at the data boundary in one pass so a replacement is never re-scanned.
export function makeWorst(pairs: [string, string][]) {
  const map = new Map(pairs)
  const re = new RegExp(pairs.map(([a]) => a.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&")).join("|"), "g")
  const walk = (v: unknown): unknown => {
    if (typeof v === "string") return v.replace(re, (m) => map.get(m) ?? m)
    if (Array.isArray(v)) return v.map(walk)
    if (v && typeof v === "object" && Object.getPrototypeOf(v) === Object.prototype) {
      const o: Record<string, unknown> = {}
      for (const [k, x] of Object.entries(v)) o[k] = k === "id" || k === "key" || k === "icon" ? x : walk(x)
      return o
    }
    return v
  }
  return <T,>(v: T) => walk(v) as T
}
