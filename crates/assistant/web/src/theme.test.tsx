// @vitest-environment jsdom
import { readFileSync } from "node:fs"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"

/**
 * The theme picker: palette and mode chosen apart, kept in the browser, applied before the first paint by index.html
 * and live by src/theme.ts, « Système » following the OS. The OS preference is a stubbed matchMedia whose change the
 * test fires.
 */
let systemDark = false
let mediaListeners: (() => void)[] = []
function stubSystem(dark: boolean) {
  systemDark = dark
  mediaListeners = []
  vi.stubGlobal("matchMedia", (query: string) => ({
    get matches() { return query.includes("dark") ? systemDark : false },
    media: query,
    addEventListener: (_: string, l: () => void) => { mediaListeners.push(l) },
    removeEventListener: () => {},
  }))
}
const flipSystem = (dark: boolean) => act(() => { systemDark = dark; mediaListeners.forEach((l) => l()) })
const html = () => document.documentElement

async function theme() {
  vi.resetModules()
  return import("./theme")
}

beforeEach(() => {
  localStorage.clear()
  html().removeAttribute("data-theme")
  html().style.colorScheme = ""
  location.hash = ""
  stubSystem(false)
  Element.prototype.getAnimations ??= () => []
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.restoreAllMocks() })

describe("the kept theme", () => {
  it("defaults to Moss following the system, and ignores an unreadable or invalid record part by part", async () => {
    const t = await theme()
    expect(t.readChoice()).toEqual({ family: "moss", mode: "system" })
    localStorage.setItem(t.THEME_KEY, "{not json")
    expect(t.readChoice()).toEqual({ family: "moss", mode: "system" })
    localStorage.setItem(t.THEME_KEY, JSON.stringify({ family: "solarized", mode: "dark" }))
    expect(t.readChoice()).toEqual({ family: "moss", mode: "dark" })
    localStorage.setItem(t.THEME_KEY, JSON.stringify({ family: "ayu", mode: "bright" }))
    expect(t.readChoice()).toEqual({ family: "ayu", mode: "system" })
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("blocked") })
    expect(t.readChoice()).toEqual({ family: "moss", mode: "system" })
  })

  it("follows the system live in « Système », and holds an explicit mode whatever the system says", async () => {
    const t = await theme()
    t.initTheme()
    expect([html().dataset.theme, html().style.colorScheme]).toEqual(["moss-light", "light"])
    flipSystem(true)
    expect([html().dataset.theme, html().style.colorScheme]).toEqual(["moss-dark", "dark"])
    act(() => t.setTheme({ family: "nord", mode: "light" }))
    expect(html().dataset.theme).toBe("nord-light")
    flipSystem(false)
    flipSystem(true)
    expect([html().dataset.theme, html().style.colorScheme]).toEqual(["nord-light", "light"])
    act(() => t.setTheme({ mode: "system" }))
    expect(html().dataset.theme).toBe("nord-dark")
    expect(JSON.parse(localStorage.getItem(t.THEME_KEY)!)).toEqual({ family: "nord", mode: "system" })
  })

  it("keeps working when the browser refuses to store the choice", async () => {
    const t = await theme()
    t.initTheme()
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("quota") })
    act(() => t.setTheme({ family: "ayu", mode: "dark" }))
    expect(html().dataset.theme).toBe("ayu-dark")
  })

  it.each([
    [null, false, "moss-light"],
    [null, true, "moss-dark"],
    [{ family: "tide", mode: "dark" }, false, "tide-dark"],
    [{ family: "ayu", mode: "system" }, true, "ayu-dark"],
    [{ family: "nord", mode: "light" }, true, "nord-light"],
    ["garbage", true, "moss-dark"],
  ] as const)("applies %j before the first paint (system dark: %s) as the app would", async (kept, dark, expected) => {
    stubSystem(dark)
    if (kept !== null) localStorage.setItem("assistant.theme", typeof kept === "string" ? kept : JSON.stringify(kept))
    // index.html's own inline script, run as the browser runs it.
    const page = readFileSync(`${process.cwd()}/index.html`, "utf8")
    const script = page.match(/<script>([\s\S]*?)<\/script>/)![1]
    new Function(script)()
    expect(html().dataset.theme).toBe(expected)
    expect(html().style.colorScheme).toBe(expected.endsWith("dark") ? "dark" : "light")
    // The app's own reading agrees.
    const t = await theme()
    t.initTheme()
    expect(html().dataset.theme).toBe(expected)
  })
})

describe("the picker in the engine's page", () => {
  function host() {
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
      const p = new URL(String(input), "http://127.0.0.1:8711").pathname
      const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } })
      if (p === "/api/v1/session") return json({ via: "cookie" })
      if (p === "/api/v1/tasks" || p === "/api/v1/cards") return json({ items: [], watermark: 0 })
      if (p === "/api/v1/reminders") return json({ reminders: [] })
      if (p === "/api/v1/reminder-firings") return json({ notices: [] })
      return new Response(JSON.stringify({ code: "not_found" }), { status: 404, headers: { "content-type": "application/problem+json" } })
    }))
  }
  async function open() {
    vi.resetModules()
    const t = await import("./theme")
    t.initTheme()
    const { App } = await import("./app")
    render(<App />)
    await act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)) })
  }
  const panel = () => document.querySelector<HTMLElement>('[data-section="theme-picker"]')

  it("is reachable from the sidebar and the narrow header, and sets palette and mode apart, kept for the next load", async () => {
    host()
    await open()
    expect(await screen.findByRole("heading", { level: 1, name: "Rien ne vous attend." })).toBeTruthy()
    const triggers = [...document.querySelectorAll<HTMLElement>('[data-action="theme-open"]')]
    expect(triggers).toHaveLength(2)
    expect(triggers[0].closest('nav[aria-label="Écrans"]')).toBeTruthy()
    expect(triggers[1].closest("header")).toBeTruthy()
    expect(triggers[0].getAttribute("aria-label")).toBe("Thème : Moss, Système")
    fireEvent.click(triggers[0])
    await waitFor(() => expect(panel()).toBeTruthy())
    const p = within(panel()!)
    const radios = (section: string) => [...panel()!.querySelectorAll<HTMLElement>(`[data-section="${section}"] [role="radio"]`)].filter((r) => r.tagName !== "INPUT").map((r) => r.textContent)
    expect([...radios("theme-family"), ...radios("theme-mode")]).toEqual(["Moss", "Tide", "Ayu", "Nord", "Système", "Clair", "Sombre"])
    // On a wide screen the same panel places the nav and the docked chat.
    expect([...radios("layout-nav"), ...radios("layout-dock")]).toEqual(["Haut", "Gauche", "Droite", "Bas", "Affiché", "Masqué"])
    fireEvent.click(p.getByRole("radio", { name: "Tide", hidden: true }))
    expect(html().dataset.theme).toBe("tide-light")
    fireEvent.click(p.getByRole("radio", { name: "Sombre", hidden: true }))
    expect([html().dataset.theme, html().style.colorScheme]).toEqual(["tide-dark", "dark"])
    expect(p.getByRole("radio", { name: "Sombre", hidden: true }).getAttribute("aria-checked")).toBe("true")
    expect(triggers[0].getAttribute("aria-label")).toBe("Thème : Tide, Sombre")
    // The six tabs are still there.
    const nav = screen.getByRole("navigation", { name: "Écrans" })
    expect(within(nav).getAllByRole("link").map((a) => a.querySelector("span")?.textContent)).toEqual(["Aujourd’hui", "Travail", "Workflows", "Conversation", "Personas", "Administration"])
    // A reload applies the kept choice.
    cleanup()
    html().dataset.theme = "moss-light"
    await open()
    expect(html().dataset.theme).toBe("tide-dark")
  })
})
