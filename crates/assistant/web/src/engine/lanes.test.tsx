// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest"
import { act, cleanup, render } from "@testing-library/react"
import { Lanes, Tile, laneCount } from "./lanes"

/** Heights by a tile's text, the width of the frame, and what the observers were given: jsdom lays nothing out. */
let width = 1500
let heights: Record<string, number> = {}
let resized: (() => void)[] = []
beforeEach(() => {
  width = 1500; heights = { a: 400, b: 100, c: 200, d: 100, e: 100 }; resized = []
  vi.stubGlobal("ResizeObserver", class { constructor(run: () => void) { resized.push(run) } observe() {} unobserve() {} disconnect() {} })
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(() => width)
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) { return heights[this.textContent ?? ""] ?? 0 })
})
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals() })

const Page = ({ names, dock = "off" }: { names: string[]; dock?: string }) => (
  <div data-dock={dock}><Lanes><section className="contents">{names.map((n) => <Tile key={n}>{n}</Tile>)}</section></Lanes></div>
)
const tile = (name: string) => [...document.querySelectorAll<HTMLElement>("[data-tile]")].find((t) => t.textContent === name)!
const lane = (name: string) => Number(tile(name).style.gridArea.split("/")[1])
const row = (name: string) => Number(tile(name).style.gridArea.split("/")[0])
const resize = () => act(async () => { resized.forEach((run) => run()) })

it("gives three columns to a wide screen, two beside the chat or on a laptop, one to a phone", () => {
  expect([[1880, false], [1520, true], [1200, false], [2300, true], [360, false], [600, true]].map(([w, d]) => laneCount(w as number, d as boolean))).toEqual([3, 2, 2, 3, 1, 1])
})

it("puts the first tiles at the top and fills the shortest column, the page keeping its order", () => {
  render(<Page names={["a", "b", "c", "d", "e"]} />)
  expect(["a", "b", "c", "d", "e"].map(lane)).toEqual([1, 2, 3, 2, 3])
  expect([row("a"), row("b"), row("c")]).toEqual([1, 1, 1])
  // 100 px and the gap, in rows of 4 px.
  expect(row("d")).toBe(33)
  expect([...document.querySelectorAll("[data-tile]")].map((t) => t.textContent)).toEqual(["a", "b", "c", "d", "e"])
})

it("keeps each tile in its column from the first moment, when one shrinks, grows or arrives", async () => {
  heights = { a: 400, b: 200, c: 220, d: 250, e: 250 }
  const { rerender } = render(<Page names={["a", "b", "c", "d", "e"]} />)
  const before = ["a", "b", "c", "d", "e"].map(lane)
  expect(before).toEqual([1, 2, 3, 2, 3])
  // Balanced anew, « e » would stand exactly where « d » was: a click meant for one approves the other.
  heights.c = 180
  await resize()
  expect(["a", "b", "c", "d", "e"].map(lane)).toEqual(before)
  heights.b = 900
  await resize()
  expect([lane("d"), row("d")]).toEqual([2, 233])
  heights.f = 100
  rerender(<Page names={["f", "a", "b", "c", "d", "e"]} />)
  await act(async () => { await new Promise((r) => setTimeout(r, 0)) })
  expect(["a", "b", "c", "d", "e"].map(lane)).toEqual(before)
  expect(row("f")).toBe(1)
})

it("gives a tile its column only once it has something to show", async () => {
  heights = { a: 400, b: 0, c: 200, d: 100 }
  render(<Page names={["a", "b", "c", "d"]} />)
  expect(["a", "c", "d"].map(lane)).toEqual([1, 2, 3])
  heights.b = 50
  await resize()
  expect([lane("c"), lane("d")]).toEqual([2, 3])
  expect([lane("b"), row("b")]).toEqual([2, 1])
})

it("goes back to one list on a narrow screen", async () => {
  render(<Page names={["a", "b"]} />)
  width = 500
  await resize()
  expect([tile("b").style.gridArea, document.querySelector<HTMLElement>("[data-lanes]")!.dataset.lanes]).toEqual(["", "1"])
})
