// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { OMNIROUTE, chatModel, fakeHome, json, type Options } from "./admin/first-run-host"

/**
 * Where the first-run flow shows: instead of the empty Today and Conversation while the home has no usable chat
 * model, never on a home that works, and never in the way of Administration. A fake host serves synthetic data only.
 */
const engineRoutes: Options["other"] = (call) => {
  const p = call.path
  if (p === "/api/v1/session") return json(200, { via: "cookie" })
  if (p === "/api/v1/tasks" || p === "/api/v1/cards") return json(200, { items: [], watermark: 0 })
  if (p === "/api/v1/reminders") return json(200, { reminders: [] })
  if (p === "/api/v1/reminder-firings") return json(200, { notices: [] })
  if (p === "/api/v1/scheduled-tasks") return json(200, { scheduled_tasks: [] })
  if (p === "/api/v1/personas") return json(200, { personas: [{ id: "coordinator" }] })
  if (p === "/api/v1/personas/coordinator/conversations") return json(200, { sessions: [] })
  return undefined
}

const working = { providers: [{ ...OMNIROUTE, credential: "stored" }], models: [chatModel("omniroute", "m")], agents: [{ role: "assistant", model: "omniroute/m" }] }
const settle = () => act(async () => { for (let i = 0; i < 12; i++) await new Promise((r) => setTimeout(r, 0)) })
async function open(hash: string, options: Options = {}) {
  const host = fakeHome({ ...options, other: engineRoutes })
  location.hash = hash
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
  return host
}
const flow = () => document.querySelector("[data-screen=first-run]")
const shell = () => document.querySelector('[data-section="shell"]')

beforeEach(() => {
  location.hash = ""
  localStorage.clear()
  history.replaceState(null, "")
  Element.prototype.getAnimations ??= () => []
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: false, media: query, addEventListener: () => {}, removeEventListener: () => {} }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("the first-run entry", () => {
  it("replaces Today on a home without a usable chat model, and no screen of the shell is shown", async () => {
    await open("aujourdhui")
    expect(flow()).toBeTruthy()
    expect(shell()).toBeNull()
    expect(screen.getByRole("heading", { name: "Connectez un fournisseur" })).toBeTruthy()
  })

  it("replaces the Conversation screen too", async () => {
    await open("conversation")
    expect(flow()).toBeTruthy()
    expect(shell()).toBeNull()
  })

  it("never shows on a home that already works, and writes nothing", async () => {
    const { calls } = await open("aujourdhui", { home: working })
    expect(flow()).toBeNull()
    expect(shell()).toBeTruthy()
    expect(calls.filter((c) => c.method !== "GET")).toEqual([])
  })

  it("does not show when the service has no administration to read, as on a home without it", async () => {
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
      const reply = engineRoutes({ method: "GET", path: new URL(String(input), "http://127.0.0.1:8711").pathname, body: null })
      return reply ?? json(503, { code: "admin_unavailable" })
    }))
    location.hash = "aujourdhui"
    vi.resetModules()
    const { App } = await import("../app")
    render(<App />)
    await settle()
    expect(flow()).toBeNull()
    expect(shell()).toBeTruthy()
  })

  it("leaves Administration reachable on a home that needs the flow", async () => {
    await open("administration")
    expect(flow()).toBeNull()
    expect(document.querySelector("[data-screen=admin]")).toBeTruthy()
    expect(within(screen.getByRole("navigation", { name: "Administration" })).getAllByRole("button")).toHaveLength(12)
  })

  it("offers Administration from the flow itself", async () => {
    await open("aujourdhui")
    const link = within(flow() as HTMLElement).getByRole("link", { name: /Administration/ })
    expect(link.getAttribute("href")).toBe("#administration")
  })

  it("comes back to the flow from Administration until the owner opens the Coordinator, then shows the shell on its conversation", async () => {
    const host = await open("administration")
    expect(flow()).toBeNull()
    // The owner finishes the setup in Administration, then goes back to Today: the flow shows its last step.
    Object.assign(host.home, structuredClone(working), { revision: 5 })
    await act(async () => { location.hash = "aujourdhui"; window.dispatchEvent(new HashChangeEvent("hashchange")) })
    await settle()
    expect(flow()).toBeTruthy()
    fireEvent.click(await screen.findByRole("button", { name: "Parler au Coordinateur" }))
    await settle()
    expect(flow()).toBeNull()
    expect(shell()).toBeTruthy()
    expect(location.hash).toBe("#conversation/coordinator")
  })
})
