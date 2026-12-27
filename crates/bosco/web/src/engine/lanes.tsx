import { useLayoutEffect, useRef, type ComponentProps } from "react"
import { cn } from "cn"

/** One row of the grid, in px: Firefox stops at 10,000 rows, which 1 px rows would reach on a long day. */
const ROW = 4
const GAP = 28

/**
 * How many columns fit in `width` px. With the chat beside, the screen stays at two unless it is very wide, so a card
 * next to a conversation keeps a comfortable line.
 */
export const laneCount = (width: number, docked: boolean) => (width >= (docked ? 2080 : 1440) ? 3 : width >= 800 ? 2 : 1)

/**
 * Tiles of unequal heights in one, two or three columns, without holes. In the page they stay one list in order of
 * importance: a phone, the keyboard and a screen reader follow it, and the first tiles make the top of the columns.
 * From the moment it shows something, a tile keeps its column while the number of columns does not change: a card
 * that grows, opens or arrives never sends another to the other side of the screen, under a finger about to approve.
 */
export function Lanes({ className, ...props }: ComponentProps<"div">) {
  const root = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const el = root.current!
    if (typeof ResizeObserver === "undefined") return
    let columns = 0
    let laneOf = new WeakMap<Element, number>()
    const seen = new Set<Element>()
    const place = () => {
      const tiles = [...el.querySelectorAll<HTMLElement>("[data-tile]")]
      for (const old of seen) if (!tiles.includes(old as HTMLElement)) { sizes.unobserve(old); seen.delete(old) }
      for (const tile of tiles) if (!seen.has(tile)) { sizes.observe(tile); seen.add(tile) }
      const n = laneCount(el.clientWidth, el.closest<HTMLElement>("[data-dock]")?.dataset.dock === "on")
      if (n !== columns) {
        laneOf = new WeakMap()
        columns = n
        el.dataset.lanes = String(n)
        el.style.setProperty("--lanes", String(n))
      }
      const ends = Array<number>(n).fill(0)
      for (const tile of tiles) {
        if (n === 1) { tile.style.removeProperty("grid-area"); continue }
        const height = tile.offsetHeight
        // Nothing to show yet: it takes the shortest column once it has something.
        if (height === 0) { tile.style.gridArea = "1 / 1 / span 1 / span 1"; continue }
        const lane = laneOf.get(tile) ?? ends.indexOf(Math.min(...ends))
        laneOf.set(tile, lane)
        const span = Math.ceil((height + GAP) / ROW)
        tile.style.gridArea = `${ends[lane] + 1} / ${lane + 1} / span ${span} / span 1`
        ends[lane] += span
      }
    }
    const sizes = new ResizeObserver(place)
    // Tiles also come and go inside children that read on their own.
    const tree = new MutationObserver(place)
    sizes.observe(el)
    tree.observe(el, { childList: true, subtree: true })
    place()
    return () => { sizes.disconnect(); tree.disconnect() }
  }, [])
  return <div ref={root} className={cn("wn-lanes flex min-w-0 flex-col gap-7", className)} {...props} />
}

/** One tile of `Lanes`, at any depth under it as long as what is between is `display: contents`. */
export const Tile = ({ className, ...props }: ComponentProps<"div">) => <div data-tile="" className={cn("min-w-0 empty:hidden", className)} {...props} />
