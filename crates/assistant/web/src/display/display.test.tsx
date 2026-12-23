// @vitest-environment jsdom
import { act, cleanup, render, screen, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { DisplayView } from "./display"
import { displayOf } from "./read"

const draw = (blocks: unknown[], more: object = {}) =>
  render(<DisplayView display={displayOf({ title: "Dépenses", summary: "Surtout la voiture.", blocks, ...more })!} />)

/** What is read on the page, with ordinary spaces. */
const read = (element: Element = document.body) => element.textContent!.replace(/[\u00a0\u202f]/g, " ")

const SVG = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 360 90' aria-label='a > b'><rect width='9' height='9' fill='var(--chart-1)'/><text x='1' y='9' fill='var(--foreground)'>ici</text></svg>"

beforeEach(() => {
  document.documentElement.dataset.theme = "moss-light"
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} })
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); document.documentElement.removeAttribute("style") })

describe("a display", () => {
  it("reads as its title, its sentence, then its blocks", () => {
    draw([{ type: "text", label: "À faire", text: "**Demander** le remboursement de `13,99 €`.\n\n- vidéo\n- garage" }])
    expect(screen.getByRole("heading", { name: "Dépenses" })).toBeTruthy()
    expect(read()).toContain("Surtout la voiture.")
    expect(screen.getByText("Demander").tagName).toBe("STRONG")
    expect(screen.getAllByRole("listitem").map((li) => li.textContent)).toEqual(["vidéo", "garage"])
  })

  it("keeps what comes from outside as text: no markup, no link", () => {
    draw([{ type: "text", text: "<img src=x onerror=alert(1)> [Payer](https://x.test) https://x.test/a" }])
    expect(document.querySelector("a, img")).toBeNull()
    expect(read()).toContain("<img src=x onerror=alert(1)> [Payer](https://x.test) https://x.test/a")
  })

  it("draws the address of an item as a link that shows its site and opens outside", () => {
    draw([{ type: "list", items: [
      { title: "Un nouveau modèle", text: "Voir https://autre.test", url: "https://www.lemonde.fr/pixels/article?x=1" },
      { title: "Réseau", url: "http://192.168.1.4:8443/x" }] }])
    const links = screen.getAllByRole("link") as HTMLAnchorElement[]
    expect(links.map((a) => [read(a), a.getAttribute("href")])).toEqual([
      ["lemonde.fr : Un nouveau modèle", "https://www.lemonde.fr/pixels/article?x=1"], ["192.168.1.4:8443 : Réseau", "http://192.168.1.4:8443/x"]])
    for (const a of links) expect([a.target, a.rel]).toEqual(["_blank", "noopener noreferrer nofollow"])
  })

  it.each(["javascript:alert(1)", "mailto:a@b.test", "data:text/html,x", "/admin", "https://banque.fr@pirate.test/", ""])("never links to %s", (url) => {
    draw([{ type: "list", items: [{ title: "Reste", url }] }])
    expect(document.querySelector("a")).toBeNull()
    expect(screen.getByText("Reste")).toBeTruthy()
  })

  it("marks a warning in words, not by its colour alone", () => {
    draw([{ type: "text", tone: "warning", text: "Coupez le courant." }])
    expect(screen.getByRole("note").textContent).toContain("Attention")
  })

  it("draws a list: value and unit, state in words, quotation, groups, numbers", () => {
    draw([{ type: "list", label: "Comparées", numbered: true, items: [
      { title: "Cadence", text: "Dès la naissance.", quote: "De la maternité aux premiers pas", value: 419, unit: "€", state: "ok", state_text: "mon choix", group: "Ville" },
      { title: "Sentier", value: 1549.5, unit: "€", state: "bad", group: "Forêt" }] }])
    const items = screen.getAllByRole("listitem")
    expect(items.map(read)).toEqual(["1Cadencemon choixDès la naissance.« De la maternité aux premiers pas »419 €", "2Sentierproblème1 549,50 €"])
    expect(items[0].querySelector("q, blockquote")).toBeTruthy()
    expect(screen.getAllByRole("heading").map((h) => h.textContent)).toEqual(["Dépenses", "Comparées", "Ville", "Forêt"])
  })

  it("says that an empty list or table holds nothing", () => {
    draw([{ type: "list", label: "Aujourd’hui", items: [] }, { type: "table", columns: [{ label: "" }, { label: "Prix" }], rows: [] }])
    expect(screen.getAllByText("Rien.")).toHaveLength(2)
  })

  it("names every cell of a table by its column, for the records of a phone", () => {
    draw([{ type: "table", columns: [{ label: "" }, { label: "Poids", unit: "kg" }, { label: "Avant le" }], rows: [["Cadence", 8.9, "2026-12-24"], ["Plume", null, "non"]] }])
    const rows = screen.getAllByRole("row").slice(1)
    expect(within(rows[0]).getAllByRole("cell").map(read)).toEqual(["Poids8,9 kg", "Avant le24 décembre 2026"])
    expect(within(rows[0]).getByRole("rowheader").textContent).toBe("Cadence")
    expect(within(rows[1]).getAllByRole("cell").map(read)).toEqual(["Poids—", "Avant lenon"])
  })

  it("draws bars with every value written, the goal and the zone named", () => {
    draw([{ type: "chart", kind: "bar", unit: "h", x: ["lundi", "mardi"], series: [{ name: "Sommeil", y: [7.18, null] }, { name: "Sieste", y: [0.5, 0] }],
      goal: { value: 8, label: "objectif" }, zone: { to: 6, label: "trop peu", state: "bad" } }])
    const bars = screen.getAllByRole("listitem")
    expect(bars.map(read)).toEqual(["lundiSommeil : 7 h 11Sieste : 30 min", "mardiSommeil : —Sieste : 0 h"])
    expect(read()).toContain("objectif : 8 h")
    expect(read()).toContain("trop peu : jusqu’à 6 h")
  })

  it("draws a curve that a screen reader can follow, with its values one click away", () => {
    draw([{ type: "chart", kind: "line", label: "Nuit", unit: "°C", x: ["0", "3", "6", "9"], series: [{ name: "Dehors", y: [2, null, -3, 4] }] }])
    expect(read(screen.getByRole("img", { name: /^Nuit/ })).length).toBeGreaterThan(0)
    expect(screen.getByRole("img").getAttribute("aria-label")!.replace(/\u00a0/g, " ")).toBe("Nuit. Dehors : 2 °C (0), puis 4 °C (9) ; de -3 °C (6) à 4 °C (9)")
    // The missing hour is a gap: two strokes, never a line across it.
    expect(document.querySelectorAll("[data-series='0'] path")).toHaveLength(1)
    expect(document.querySelector("[data-series='0'] path")!.getAttribute("d")!.match(/M/g)).toHaveLength(2)
    expect(within(screen.getByText("Les valeurs").closest("details")!).getAllByRole("row", { hidden: true })).toHaveLength(5)
  })

  it("draws the rest when it meets a block, a field or a word it does not know", () => {
    draw([{ type: "calendar", days: [] }, { type: "list", items: [{ title: "Reste", state: "purple", later: 1 }, 7] }, { type: "chart", kind: "bar" }, { type: "text", text: "Fin." }])
    expect(screen.getByText("Cette partie n’est pas connue de cette version de Bosco.")).toBeTruthy()
    expect(screen.getByText("Cette partie est illisible.")).toBeTruthy()
    expect(screen.getByText("Reste")).toBeTruthy()
    expect(screen.getByText("Fin.")).toBeTruthy()
  })

  it("puts a chart beside a short list, and nothing else", () => {
    const chart = { type: "chart", kind: "bar", x: ["a"], series: [{ name: "s", y: [1] }] }
    const list = (n: number) => ({ type: "list", items: Array.from({ length: n }, (_, i) => ({ title: `t${i}` })) })
    draw([chart, list(3), { type: "text", text: "x" }, chart, list(9)])
    expect(document.querySelectorAll("[data-beside]")).toHaveLength(1)
    expect(document.querySelector("[data-beside]")!.querySelectorAll("section")).toHaveLength(2)
  })
})

describe("data nobody laid out", () => {
  it("is drawn letter for letter: no mark, no heading, no link, no picture", () => {
    const text = "**Bosco** : `ok`\n- 2**3  = 8\n« ici » : https://x.test"
    render(<DisplayView literal display={displayOf({ title: "Bosco", summary: "**ok**", blocks: [
      { type: "text", label: "Corps", text },
      { type: "list", items: [{ title: "**Ouvrir**", text, url: "https://x.test/a", group: "G", image: "media:a" }] },
      { type: "drawing", alt: "Un plan", svg: SVG }] })!} />)
    expect(document.querySelector("strong, code, a, img, svg image, h1, h2, h3, h4, h5, h6, ul ul")).toBeNull()
    expect(document.body.textContent!.split(text)).toHaveLength(3)
    for (const words of ["Bosco", "**ok**", "**Ouvrir**", "https://x.test/a", "Un plan"]) expect(document.body.textContent).toContain(words)
  })
})

describe("a drawing", () => {
  it("is an image that carries the palette and the font, and follows a theme change", async () => {
    document.documentElement.style.setProperty("--foreground", "#111111")
    document.documentElement.style.setProperty("--wn-gr", "#00aa00")
    draw([{ type: "drawing", alt: "Un carré.", svg: SVG }])
    const source = () => decodeURIComponent((screen.getByRole("img", { name: "Un carré." }) as HTMLImageElement).src)
    expect(source()).toMatch(/^data:image\/svg\+xml/)
    expect(source()).toContain("--foreground:#111111")
    expect(source()).toContain("--ok:#00aa00")
    expect(source()).toContain("@font-face")
    // The rules stand inside the root, even when an attribute of the root holds « > ».
    const drawn = new DOMParser().parseFromString(source().replace(/^[^,]*,/, ""), "image/svg+xml").documentElement
    expect([drawn.tagName, drawn.firstElementChild!.tagName, drawn.getAttribute("aria-label")]).toEqual(["svg", "style", "a > b"])
    expect(document.querySelector("svg rect")).toBeNull()
    await act(async () => {
      document.documentElement.style.setProperty("--foreground", "#eeeeee")
      document.documentElement.dataset.theme = "moss-dark"
    })
    expect(source()).toContain("--foreground:#eeeeee")
  })

  it("gives its description when it cannot be drawn", () => {
    draw([{ type: "drawing", alt: "Le plan du salon.", svg: "<svg" }])
    expect(screen.queryByRole("img")).toBeNull()
    expect(screen.getByText("Le plan du salon.")).toBeTruthy()
  })
})
