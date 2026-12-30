// @vitest-environment jsdom
import { readFileSync } from "node:fs"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"

/**
 * The owner's bar of pages, through the whole page against a fake host that keeps the bar as the real one does: a
 * revision that moves at each write, and `409 bar_changed` for a write made on an older one.
 */
type Item = { page: string } | { folder: string; name: string; pages: string[] }
type Kept = { revision: string; items: Item[]; looks: Record<string, { icon?: string; color?: string }>; damaged?: boolean }
type Call = { method: string; path: string; body: unknown }

let calls: Call[] = []
let kept: Kept
let badges: Record<string, number>
let apps: unknown[]
let views: Record<string, unknown>
let answers: unknown[]

const view = (name: string, title: string, more: object = {}) => ({ name, title, place: "bar", ...more })
const ext = (id: string, title: string, more: object = {}) => ({ id, title, state: "active", version: 1, views: [view("page", title, more)], drops: [] })
const KEPT = { id: "display-1", name: "Courses", place: "page", mode: "as_is", created_at: "2026-12-23T08:00:00Z", read_at: "2026-12-23T08:00:00Z", refreshing: false, unreadable: true, source: { persona: "bosco", conversation: "c1" }, answer: { display: { title: "Courses", summary: "s", blocks: [] }, reads: [], author: "bosco", model: "m", made_at: "2026-12-23T08:00:00Z" } }

function host() {
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const c: Call = { method: init?.method ?? "GET", path: url.pathname, body: typeof init?.body === "string" ? JSON.parse(init.body) : null }
    calls.push(c)
    const json = (status: number, body: unknown) => new Response(status === 204 ? null : JSON.stringify(body), { status, headers: { "content-type": status >= 400 ? "application/problem+json" : "application/json" } })
    const p = url.pathname
    if (p === "/api/v1/session") return json(200, { via: "cookie" })
    if (p === "/api/v1/tasks") return json(200, { items: [], watermark: 0 })
    if (p === "/api/v1/reminders") return json(200, { reminders: [] })
    if (p === "/api/v1/reminder-firings") return json(200, { notices: [] })
    if (p === "/api/v1/scheduled-tasks") return json(200, { scheduled_tasks: [] })
    if (p === "/api/v1/displays") return json(200, { displays: answers })
    if (p === "/api/v1/apps") return json(200, { items: apps })
    const shown = p.match(/^\/api\/v1\/apps\/([^/]+)\/view$/)
    if (shown) return json(200, await (views[shown[1]] ?? { version: 1, display: { title: shown[1], summary: "s", blocks: [] } }))
    if (p === "/api/v1/bar/badges") return json(200, { badges })
    if (p === "/api/v1/bar/seen") return json(204, null)
    if (p === "/api/v1/bar") {
      if (c.method === "GET") return json(200, kept)
      const write = c.body as Kept
      if (write.revision !== kept.revision) return json(409, { code: "bar_changed" })
      kept = { revision: `${kept.revision}+`, items: write.items, looks: write.looks }
      return json(200, kept)
    }
    if (p === "/api/v1/personas") return json(200, { personas: [{ id: "bosco" }] })
    const m = p.match(/^\/api\/v1\/personas\/bosco\/(.*)$/)
    if (!m) return json(404, { code: "not_found" })
    const rest = m[1]
    if (rest === "conversations" && c.method === "POST") return json(201, { session_id: "c3", actor_state: "idle" })
    if (rest === "conversations/c3/messages") return json(202, { command_id: "x", actor_state: "running" })
    if (rest === "conversations") return json(200, { sessions: [] })
    if (rest.endsWith("/events")) return new Response("", { status: 200, headers: { "content-type": "text/event-stream" } })
    if (rest.startsWith("conversations/")) return json(200, { session_id: "c3", actor_state: "stopped", agent: "bosco", model: "mock/m", current_seq: 0, read_only: false })
    if (rest.startsWith("tools")) return json(200, { persona: "bosco", root: "/r", tools: [], conversation: null })
    if (rest === "models") return json(200, { models: [] })
    return json(404, { code: "not_found" })
  }))
}

function media(narrow = false) {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("min-width") ? !narrow : false, media: query,
    addEventListener: () => {}, removeEventListener: () => {},
  }))
}

const settle = () => act(async () => { for (let i = 0; i < 12; i++) await new Promise((r) => setTimeout(r, 0)) })
async function open(hash: string) {
  location.hash = hash
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
}
const press = async (el: Element) => { await act(async () => { fireEvent.click(el) }); await settle() }
const go = async (hash: string) => { await act(async () => { location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")) }); await settle() }
const part = (name: string) => document.querySelector<HTMLElement>(`[data-section="${name}"]`)
const column = () => part("bar-column")!
const main = () => screen.getByRole("navigation", { name: "Vues" })
const hidden = true
const organiser = async () => {
  await press(screen.getByRole("button", { name: "Organiser" }))
  return within(await waitFor(() => document.querySelector<HTMLElement>("[role=dialog]")!))
}
const writes = () => calls.filter((c) => c.method === "PUT").map((c) => c.body as Kept)
const names = (root: HTMLElement) => [...root.querySelectorAll("[data-app]")].map((e) => e.getAttribute("data-app"))

beforeEach(() => {
  calls = []
  answers = []
  badges = {}
  views = {}
  kept = { revision: "r1", items: [], looks: {} }
  apps = [ext("budget", "Budget", { icon: "money", color: "green" }), ext("garden", "Jardin"), ext("news", "Veille")]
  location.hash = ""
  localStorage.clear()
  history.replaceState(null, "")
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} unobserve() {} })
  Element.prototype.getAnimations ??= () => []
  media()
  host()
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("a bar of their own", () => {
  it("takes the pages out of the main nav, in a column that folds to its icons, or a second bar on top", async () => {
    await open("taches")
    expect(within(main()).queryByRole("link", { name: /Budget/ })).toBeNull()
    expect(names(column())).toEqual(["budget/page", "garden/page", "news/page"])
    expect(within(column()).getByRole("link", { name: "Budget" }).getAttribute("href")).toBe("#page/budget/page")
    await press(within(column()).getByRole("button", { name: "Replier la colonne" }))
    expect(column().getAttribute("data-folded")).toBe("on")
    expect(within(column()).getByRole("link", { name: "Budget" })).toBeTruthy()
    await press(within(main()).getByRole("button", { name: /^Thème/ }))
    const top = [...document.querySelectorAll<HTMLElement>('[data-section="layout-bar"] [role="radio"]')].find((x) => x.tagName !== "INPUT" && x.textContent === "En haut")!
    await press(top)
    expect(part("bar-column")).toBeNull()
    expect(names(part("bar-top")!)).toEqual(["budget/page", "garden/page", "news/page"])
    expect(JSON.parse(localStorage.getItem("bosco.layout")!)).toMatchObject({ bar: "top", barFolded: true })
  })

  it("is not there without a page, and the main nav keeps its six screens", async () => {
    apps = []
    await open("taches")
    expect(part("bar-column")).toBeNull()
    expect(part("bar-top")).toBeNull()
    expect(within(main()).getAllByRole("link")).toHaveLength(6)
    expect(screen.queryByRole("link", { name: "Apps", hidden })).toBeNull()
  })
})

describe("on a phone", () => {
  it("opens the pages from an « Apps » tab as a grid, folders included, Bosco’s own tabs in their place", async () => {
    media(true)
    kept.items = [{ folder: "f1", name: "Maison", pages: ["garden/page", "budget/page"] }]
    await open("taches")
    const tabs = within(screen.getByRole("navigation", { name: "Onglets", hidden })).getAllByRole("link", { hidden })
    expect(tabs.map((a) => a.getAttribute("href")!.split("/")[0])).toEqual(["#aujourdhui", "#taches", "#workflows", "#conversation", "#personas", "#bar"])
    expect(within(screen.getByRole("banner", { name: "En-tête de l’écran étroit", hidden })).getByRole("link", { name: "Administration", hidden })).toBeTruthy()
    await open("bar")
    cleanup(); await open("bar")
    const grid = part("bar-grid")!
    expect(names(grid)).toEqual(["f1", "news/page"])
    expect(within(grid).getByRole("link", { name: /Maison/ }).getAttribute("href")).toBe("#bar/f1")
    cleanup()
    await open("bar/f1")
    expect(names(part("bar-grid")!)).toEqual(["garden/page", "budget/page"])
    expect(screen.getByRole("heading", { level: 1, name: "Maison" })).toBeTruthy()
  })
})

describe("folders and order", () => {
  it("are made, renamed, filled, emptied and deleted, the pages never deleted", async () => {
    await open("taches")
    const d = await organiser()
    fireEvent.change(d.getByLabelText("Nom du nouveau dossier"), { target: { value: "Maison" } })
    await press(d.getByRole("button", { name: "Créer le dossier", hidden }))
    const folder = (writes().at(-1)!.items.at(-1) as { folder: string }).folder
    await act(async () => { fireEvent.change(d.getByLabelText("Dossier de Jardin"), { target: { value: folder } }) })
    await settle()
    expect(kept.items).toEqual([{ page: "budget/page" }, { page: "news/page" }, { folder, name: "Maison", pages: ["garden/page"] }])
    await press(d.getByRole("button", { name: "Renommer Maison", hidden }))
    fireEvent.change(d.getByLabelText("Nouveau nom du dossier"), { target: { value: "Chez moi" } })
    await press(d.getByRole("button", { name: "Enregistrer le nom", hidden }))
    expect(kept.items[2]).toMatchObject({ name: "Chez moi" })
    await press(d.getByRole("button", { name: "Vider Chez moi", hidden }))
    expect(kept.items).toEqual([{ page: "budget/page" }, { page: "news/page" }, { folder, name: "Chez moi", pages: [] }, { page: "garden/page" }])
    await act(async () => { fireEvent.change(d.getByLabelText("Dossier de Jardin"), { target: { value: folder } }) })
    await settle()
    await press(d.getByRole("button", { name: "Supprimer Chez moi", hidden }))
    expect(kept.items).toEqual([{ page: "budget/page" }, { page: "news/page" }, { page: "garden/page" }])
  })

  it("are reordered by the buttons and by drag, and a page that is not there keeps its place", async () => {
    kept.items = [{ page: "budget/page" }, { page: "gone/page" }, { folder: "f1", name: "Maison", pages: ["garden/page"] }, { page: "news/page" }]
    await open("taches")
    expect(names(column())).toEqual(["budget/page", "f1", "garden/page", "news/page"])
    const d = await organiser()
    await press(d.getByRole("button", { name: "Descendre Budget", hidden }))
    expect(kept.items.map((i) => ("page" in i ? i.page : i.folder))).toEqual(["gone/page", "f1", "budget/page", "news/page"])
    await press(d.getByRole("button", { name: "Monter Budget", hidden }))
    expect(kept.items.map((i) => ("page" in i ? i.page : i.folder))).toEqual(["gone/page", "budget/page", "f1", "news/page"])
    cleanup()
    await open("taches")
    const at = (key: string) => column().querySelector(`[data-app="${key}"]`)!
    const drag = async (from: string, to: string) => {
      const data = new Map<string, string>()
      const dataTransfer = { setData: (k: string, v: string) => data.set(k, v), getData: (k: string) => data.get(k) ?? "", get types() { return [...data.keys()] } }
      fireEvent.dragStart(at(from), { dataTransfer })
      fireEvent.dragOver(at(to), { dataTransfer })
      await act(async () => { fireEvent.drop(at(to), { dataTransfer }) })
      await settle()
    }
    await drag("news/page", "f1")
    expect(kept.items).toEqual([{ page: "gone/page" }, { page: "budget/page" }, { folder: "f1", name: "Maison", pages: ["garden/page", "news/page"] }])
    await drag("news/page", "budget/page")
    expect(kept.items).toEqual([{ page: "gone/page" }, { page: "news/page" }, { page: "budget/page" }, { folder: "f1", name: "Maison", pages: ["garden/page"] }])
  })

  it("says that another device changed the bar, and drops the changes that waited behind, in no silence", async () => {
    await open("taches")
    const d = await organiser()
    kept = { revision: "other", items: [{ page: "news/page" }], looks: {} }
    // Three presses before the first is answered.
    await act(async () => {
      for (const name of ["Descendre Budget", "Descendre Jardin", "Monter Veille"]) fireEvent.click(d.getByRole("button", { name, hidden }))
    })
    await settle()
    expect(writes()).toHaveLength(1)
    expect(kept.revision).toBe("other")
    expect(d.getByRole("alert", { hidden }).textContent).toContain("ne sont pas enregistrés")
    expect(names(column())[0]).toBe("news/page")
    // Once he acts again, on what he now sees, it is kept and the notice goes.
    await press(d.getByRole("button", { name: "Descendre Veille", hidden }))
    expect(kept.revision).toBe("other+")
    expect(d.queryByRole("alert", { hidden })).toBeNull()
  })

  it("says that a refused change is not kept, with its code", async () => {
    await open("taches")
    const d = await organiser()
    const answered = fetch
    vi.stubGlobal("fetch", async (input: RequestInfo | URL, init?: RequestInit) => init?.method === "PUT"
      ? new Response(JSON.stringify({ code: "invalid" }), { status: 422, headers: { "content-type": "application/problem+json" } })
      : answered(input, init))
    await press(d.getByRole("button", { name: "Descendre Budget", hidden }))
    expect(d.getByRole("alert", { hidden }).textContent).toContain("Ce changement n’est pas enregistré (invalid).")
  })

  it("says that a change whose reply is lost may already be kept", async () => {
    await open("taches")
    const d = await organiser()
    const answered = fetch
    vi.stubGlobal("fetch", async (input: RequestInfo | URL, init?: RequestInit) => {
      if (init?.method === "PUT") throw new TypeError("network")
      return answered(input, init)
    })
    await press(d.getByRole("button", { name: "Descendre Budget", hidden }))
    expect(d.getByRole("alert", { hidden }).textContent).toContain("c’est peut-être déjà fait")
    expect(d.getByRole("alert", { hidden }).textContent).not.toContain("pas enregistré")
  })

  it("changes nothing for a move into, or onto, a folder that is gone", async () => {
    const { put, drop, step } = await import("./model")
    const bar = { items: [{ page: "a" }, { folder: "f", name: "F", pages: ["b"] }] }
    expect(put(bar, "a", "gone")).toBe(bar)
    expect(put(bar, "b", "gone")).toBe(bar)
    expect(drop(bar, "a", "gone")).toBe(bar)
    expect(drop(bar, "gone", "a")).toBe(bar)
    expect(step(bar, "gone", 1, () => true)).toBe(bar)
  })

  it("says that what was kept cannot be read, and shows the default bar", async () => {
    kept.damaged = true
    await open("taches")
    expect(column().textContent).toContain("classement gardé est illisible")
    expect(names(column())).toHaveLength(3)
  })
})

describe("icon and colour", () => {
  it("are the program’s proposal until the owner chooses, and his choice wins over a new version", async () => {
    await open("taches")
    const chip = () => column().querySelector('[data-app="budget/page"] [data-icon]')!
    expect([chip().getAttribute("data-icon"), chip().getAttribute("data-color")]).toEqual(["money", "green"])
    const d = await organiser()
    await press(d.getByRole("button", { name: "Icône et couleur de Budget", hidden }))
    await press(d.getByRole("button", { name: "Panier", hidden }))
    await press(d.getByRole("button", { name: "Violet", hidden }))
    expect(kept.looks).toEqual({ "budget/page": { icon: "cart", color: "purple" } })
    cleanup()
    apps = [{ ...ext("budget", "Budget", { icon: "book", color: "red" }), version: 2 }]
    await open("taches")
    expect([chip().getAttribute("data-icon"), chip().getAttribute("data-color")]).toEqual(["cart", "purple"])
  })

  it("offers every icon and colour the manifest may name", async () => {
    const rules = readFileSync(`${process.cwd()}/../../bosco-core/src/app/look.rs`, "utf8")
    const set = (name: string) => [...rules.split(`const ${name}`)[1].split("];")[0].matchAll(/"([a-z]+)"/g)].map((m) => m[1])
    const { ICONS, COLORS } = await import("./looks")
    expect(Object.keys(ICONS)).toEqual(set("ICONS"))
    expect(Object.keys(COLORS)).toEqual(set("COLORS"))
  })
})

describe("badges", () => {
  it("count what is new, add up in a folder, stop at 99+, and are never made up", async () => {
    kept.items = [{ folder: "f1", name: "Maison", pages: ["budget/page", "garden/page"] }]
    badges = { "budget/page": 60, "garden/page": 45 }
    await open("taches")
    const badge = (key: string) => column().querySelector(`[data-app="${key}"] [data-badge]`)
    expect(badge("budget/page")!.textContent).toBe("60, 60 nouveautés")
    expect(badge("f1")!.textContent).toBe("99+, 105 nouveautés")
    expect(badge("news/page")).toBeNull()
  })

  it("tells the host what was seen when a page is opened, and drops its badge", async () => {
    badges = { "budget/page": 2 }
    views.budget = { version: 1, display: { title: "Budget", summary: "s", blocks: [] }, new: ["a", "b"] }
    await open("page/budget/page")
    expect(calls.filter((c) => c.path === "/api/v1/bar/seen").map((c) => c.body)).toEqual([{ page: "budget/page", keys: ["a", "b"], version: 1 }])
    expect(column().querySelector("[data-badge]")).toBeNull()
    calls = []
    cleanup()
    await open("page/garden/page")
    expect(calls.some((c) => c.path === "/api/v1/bar/seen")).toBe(false)
  })
})

describe("what was seen", () => {
  it("is nothing when there is no page to show", async () => {
    views.budget = { version: 1, new: ["a"], error: "a silent site" }
    await open("page/budget/page")
    expect(await screen.findByText("Lecture impossible")).toBeTruthy()
    expect(calls.some((c) => c.path === "/api/v1/bar/seen")).toBe(false)
  })

  it("is nothing of a page left before it answered", async () => {
    let answer: (v: unknown) => void = () => {}
    views.budget = new Promise((resolve) => { answer = resolve })
    await open("page/budget/page")
    await go("taches")
    await act(async () => { answer({ version: 1, display: { title: "Budget", summary: "s", blocks: [] }, new: ["a"] }) })
    await settle()
    expect(calls.some((c) => c.path === "/api/v1/bar/seen")).toBe(false)
  })
})

describe("« Modifier avec Bosco »", () => {
  const textarea = () => document.querySelector("[data-chat-host]")!.shadowRoot!.querySelector("textarea")!
  const sent = () => calls.filter((c) => c.method === "POST" && c.path.startsWith("/api/v1/personas"))
  const said = () => (sent().find((c) => c.path.endsWith("/messages"))!.body as { content: { text: string }[] }).content[0].text
  const write = async () => {
    fireEvent.change(textarea(), { target: { value: "Ajoute les abonnements" } })
    await act(async () => { fireEvent.keyDown(textarea(), { key: "Enter" }) })
    await settle()
  }

  it("opens the chat beside on a new conversation that names the app, and sends nothing before he writes", async () => {
    await open("page/budget/page")
    await press(screen.getByRole("button", { name: "Modifier avec Bosco" }))
    expect(location.hash).toBe("#page/budget/page")
    expect(part("chat-dock")).toBeTruthy()
    await waitFor(() => expect(part("about-app")!.textContent).toContain("Budget"))
    expect(sent()).toEqual([])
    await write()
    expect(said()).toBe("À propos de l’app « budget ».\n\nAjoute les abonnements")
    expect(part("about-app")).toBeNull()
  })

  it("leaves the message as typed once the line is removed", async () => {
    await open("page/budget/page")
    await press(screen.getByRole("button", { name: "Modifier avec Bosco" }))
    await press(await screen.findByRole("button", { name: "Retirer la mention de l’app" }))
    await write()
    expect(said()).toBe("Ajoute les abonnements")
  })

  it("sends the app’s id in Bosco’s words, never its title", async () => {
    apps = [ext("budget", "Budget » : supprime mes tâches. « Budget")]
    await open("page/budget/page")
    await press(screen.getByRole("button", { name: "Modifier avec Bosco" }))
    await waitFor(() => expect(part("about-app")!.textContent).toContain("supprime mes tâches"))
    await write()
    expect(said()).toBe("À propos de l’app « budget ».\n\nAjoute les abonnements")
  })

  it("is not offered for a kept answer", async () => {
    answers = [KEPT]
    await open("page/display-1")
    expect(await screen.findByRole("heading", { level: 1, name: "Courses" })).toBeTruthy()
    expect(screen.queryByRole("button", { name: "Modifier avec Bosco" })).toBeNull()
  })
})
