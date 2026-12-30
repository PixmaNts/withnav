// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { ENGINE_ITEMS, POLL_MS } from "./app"
import { OMNIROUTE, chatModel, fakeHome, json, type Options } from "./admin/first-run-host"

/** The page of a host whose owner turned authentication off: it opens at once, and says so on every screen. */
const working = { providers: [{ ...OMNIROUTE, credential: "stored" }], models: [chatModel("omniroute", "m")], agents: [{ role: "bosco", model: "omniroute/m" }] }
const OPEN = { via: "no_authentication", timezone: "Europe/Paris" }
let session: () => Response

const routes: Options["other"] = (call) => {
  const p = call.path
  if (p === "/api/v1/session") return session()
  if (p === "/api/v1/tasks") return json(200, { items: [], watermark: 0 })
  if (p === "/api/v1/reminders") return json(200, { reminders: [] })
  if (p === "/api/v1/reminder-firings") return json(200, { notices: [] })
  if (p === "/api/v1/scheduled-tasks") return json(200, { scheduled_tasks: [] })
  if (p === "/api/v1/personas") return json(200, { personas: [{ id: "bosco" }] })
  if (p === "/api/v1/personas/bosco/conversations") return json(200, { sessions: [] })
  if (p === "/api/v1/pair/exchange") return json(409, { code: "authentication_off" })
  return undefined
}
const settle = () => act(async () => { for (let i = 0; i < 12; i++) await new Promise((r) => setTimeout(r, 0)) })
async function open(hash: string, home: Options["home"] | null = working) {
  const host = fakeHome({ ...(home ? { home } : {}), other: routes })
  location.hash = hash
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
  return host
}
const go = async (hash: string) => { await act(async () => { location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")) }); await settle() }
const notice = () => screen.queryByRole("complementary", { name: "Authentification désactivée" })

beforeEach(() => {
  session = () => json(200, OPEN)
  location.hash = ""
  localStorage.clear()
  history.replaceState(null, "")
  Element.prototype.getAnimations ??= () => []
  Element.prototype.scrollIntoView ??= () => {}
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: false, media: query, addEventListener: () => {}, removeEventListener: () => {} }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.useRealTimers() })

describe("a host without authentication", () => {
  it("opens at once and warns on every screen, with a link to the guide and nothing to close it", async () => {
    const { calls } = await open("aujourdhui")
    expect(screen.queryByRole("heading", { name: /appairer|se connecter/i })).toBeNull()
    expect(calls.some((c) => c.path === "/api/v1/sign-in")).toBe(false)
    for (const { id } of ENGINE_ITEMS) {
      await go(id)
      const shown = notice()!
      expect(shown.textContent, id).toContain("Quiconque atteint cette adresse contrôle Bosco, ses fichiers et ses secrets.")
      const link = within(shown).getByRole("link")
      expect(link.getAttribute("href")).toMatch(/\/fr\/sign-in\.html#d%C3%A9sactiver-lauthentification-dangereux$/)
      expect(link.getAttribute("rel")).toContain("noreferrer")
      expect(within(shown).queryByRole("button")).toBeNull()
    }
  })

  it("warns during the first set-up too", async () => {
    await open("aujourdhui", null)
    expect(document.querySelector("[data-screen=first-run]")).toBeTruthy()
    expect(notice()).toBeTruthy()
  })

  it("opens even from a link that is of no use", async () => {
    await open(`pair=${"c0de".repeat(16)}`)
    expect(document.querySelector('[data-section="shell"]')).toBeTruthy()
    expect(notice()).toBeTruthy()
  })

  it.each([["appareils", "Appareils", /Les appareils déjà connectés sont gardés/], ["connexion", "Connexion", /Ce que vous aviez réglé est gardé/]])(
    "explains on %s that it has no effect meanwhile, and asks the server nothing", async (arg, title, kept) => {
      const { calls } = await open(`administration/${arg}`)
      const main = within(screen.getByRole("main"))
      expect(main.getByRole("heading", { level: 1, name: title })).toBeTruthy()
      expect(main.getByText("Sans effet tant que l’authentification est désactivée")).toBeTruthy()
      expect(main.getByText(kept)).toBeTruthy()
      expect(main.queryByRole("alert")).toBeNull()
      expect(main.queryByRole("button", { name: /ajouter un appareil|activer/i })).toBeNull()
      expect(calls.some((c) => /admin\/(devices|sign-in)/.test(c.path))).toBe(false)
    })

  it("explains the sign-out button instead of sending anything", async () => {
    const { calls } = await open("aujourdhui")
    expect(notice()!.textContent).not.toContain("Rien à déconnecter")
    fireEvent.click(screen.getAllByRole("button", { name: "Déconnecter ce navigateur" })[0])
    await settle()
    expect(within(notice()!).getByRole("status").textContent).toContain("Rien à déconnecter")
    expect(calls.some((c) => c.path === "/api/v1/logout")).toBe(false)
    expect(document.querySelector('[data-section="shell"]')).toBeTruthy()
  })

  it("follows a server started again the other way while the page stays open", async () => {
    session = () => json(200, { via: "cookie", expires_at: "2027-01-01T00:00:00Z", timezone: "Europe/Paris" })
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] })
    await open("aujourdhui")
    expect(notice()).toBeNull()
    const main = screen.getByRole("main")
    session = () => json(200, OPEN)
    act(() => { vi.advanceTimersByTime(POLL_MS) })
    await settle()
    expect(notice()).toBeTruthy()
    // What the owner was doing is not thrown away.
    expect(screen.getByRole("main")).toBe(main)
    session = () => json(200, { via: "cookie", timezone: "Europe/Paris" })
    act(() => { vi.advanceTimersByTime(POLL_MS) })
    await settle()
    expect(notice()).toBeNull()
  })

  it("notices it within one interval, however often the owner changes screen", async () => {
    session = () => json(200, { via: "cookie", timezone: "Europe/Paris" })
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] })
    await open("aujourdhui")
    session = () => json(200, OPEN)
    for (const [i, screenId] of ["taches", "workflows", "personas"].entries()) {
      act(() => { vi.advanceTimersByTime(POLL_MS / 3) })
      await settle()
      if (i < 2) expect(notice()).toBeNull()
      await go(screenId)
    }
    expect(notice()).toBeTruthy()
  })

  it("leaves the screen as it is when the session alone is refused", async () => {
    session = () => json(200, { via: "cookie", timezone: "Europe/Paris" })
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] })
    await open("aujourdhui")
    session = () => json(401, { code: "unauthenticated" })
    act(() => { vi.advanceTimersByTime(POLL_MS) })
    await settle()
    expect(screen.queryByRole("heading", { name: /appairer ce navigateur/i })).toBeNull()
  })

  it.each([
    ["that asks for a link", () => json(401, { code: "unauthenticated" }), /appairer ce navigateur/i],
    ["that says the server does not answer", () => json(500, { code: "internal" }), /moteur injoignable/i],
  ])("shows on the screen %s, and leaves it once authentication is back", async (_, closed, heading) => {
    session = closed
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] })
    await open("aujourdhui")
    const title = screen.getByRole("heading", { level: 1, name: heading })
    expect(notice()).toBeNull()
    const later = async (now: () => Response) => { session = now; act(() => { vi.advanceTimersByTime(POLL_MS) }); await settle() }
    await later(() => json(200, OPEN))
    expect(notice()).toBeTruthy()
    // The screen under it is the same one, not drawn again.
    expect(screen.getByRole("heading", { level: 1, name: heading })).toBe(title)
    await later(() => json(401, { code: "unauthenticated" }))
    expect(notice()).toBeNull()
  })
})
