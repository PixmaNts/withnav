// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { nextDelay, onePerReminder } from "./reminders"
import { durationFr, everyFr, reminderRequest, toMinutes } from "./reminder-views"

/**
 * Reminders on the engine host: GET /api/v1/reminders (active), GET /api/v1/reminder-firings (unread),
 * POST /api/v1/reminders, POST /api/v1/reminders/{id}/cancel, POST /api/v1/reminder-firings/{id}/ack. A fake host keeps both lists.
 */
type Call = { method: string; path: string; headers: Record<string, string>; body: string | null }
let calls: Call[] = []

const soon = (ms: number) => new Date(Date.now() + ms).toISOString()
type Reminder = Record<string, unknown> & { id: string; state: string }
type Firing = Record<string, unknown> & { id: string; reminder_id: string }
function lists() {
  const reminders: Reminder[] = [
    { id: "t-water", label: "Arroser les plantes", kind: "every", every_minutes: 15, next_due_at: soon(10 * 60_000), state: "active", created_by: { kind: "owner" }, created_at: soon(-60_000) },
    { id: "t-budget", label: "Vérifier le relevé", kind: "once", next_due_at: soon(4 * 3_600_000), state: "active", created_by: { kind: "persona", id: "budget" }, conversation: "c9", created_at: soon(-60_000) },
  ]
  const firings: Firing[] = [
    { id: "41", reminder_id: "t-water", label: "Arroser les plantes", due_at: soon(-5 * 60_000), fired_at: soon(-5 * 60_000), occurrences: 3, created_by: { kind: "owner" } },
    { id: "40", reminder_id: "t-budget-old", label: "Payer la crèche", due_at: soon(-3_600_000), fired_at: soon(-3_600_000), occurrences: 1, created_by: { kind: "persona", id: "budget" }, conversation: "c9" },
    { id: "39", reminder_id: "t-shop", label: "Regarder le prix du vélo", due_at: soon(-3_600_000), fired_at: soon(-3_600_000), occurrences: 1, created_by: { kind: "persona", id: "shopper" }, conversation: "s1" },
  ]
  return { reminders, firings }
}

type Reply = { status: number; body?: unknown; sse?: string }
function host(override?: (c: Call, l: ReturnType<typeof lists>) => Reply | undefined) {
  const l = lists()
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const headers: Record<string, string> = {}
    new Headers(init?.headers).forEach((v, k) => { headers[k] = v })
    const c: Call = { method: init?.method ?? "GET", path: url.pathname + url.search, headers, body: typeof init?.body === "string" ? init.body : null }
    calls.push(c)
    const reply = (r: Reply) => r.sse !== undefined ? new Response(r.sse, { status: 200, headers: { "content-type": "text/event-stream" } })
      : new Response(r.body === undefined ? null : JSON.stringify(r.body), { status: r.status, headers: { "content-type": r.status >= 400 ? "application/problem+json" : "application/json" } })
    const o = override?.(c, l)
    if (o) return reply(o)
    const p = url.pathname
    if (p === "/api/v1/session") return reply({ status: 200, body: { via: "cookie", expires_at: "2027-01-08T09:00:00Z" } })
    if (p === "/api/v1/tasks") return reply({ status: 200, body: { items: [], watermark: 0 } })
    if (p === "/api/v1/reminders" && c.method === "GET") return reply({ status: 200, body: { reminders: l.reminders.filter((t) => t.state === "active") } })
    if (p === "/api/v1/reminder-firings") return reply({ status: 200, body: { firings: l.firings.filter((n) => !n.acknowledged_at) } })
    if (p === "/api/v1/reminders" && c.method === "POST") {
      const b = JSON.parse(c.body!)
      const t: Reminder = { id: "t-new", label: b.label, kind: b.every_minutes ? "every" : "once", ...(b.every_minutes ? { every_minutes: b.every_minutes } : {}), next_due_at: b.at ?? soon((b.in_minutes ?? b.every_minutes) * 60_000), state: "active", created_by: { kind: "owner" }, created_at: soon(0) }
      l.reminders.unshift(t)
      return reply({ status: 201, body: t })
    }
    const cancel = p.match(/^\/api\/v1\/reminders\/([^/]+)\/cancel$/)
    if (cancel) { const t = l.reminders.find((x) => x.id === cancel[1])!; t.state = "cancelled"; delete t.next_due_at; return reply({ status: 200, body: t }) }
    const ack = p.match(/^\/api\/v1\/reminder-firings\/([^/]+)\/ack$/)
    if (ack) { const n = l.firings.find((x) => x.id === ack[1])!; n.acknowledged_at = soon(0); return reply({ status: 200, body: n }) }
    if (p === "/api/v1/personas") return reply({ status: 200, body: { personas: [{ id: "bosco" }, { id: "budget" }, { id: "shopper" }] } })
    const conv = p.match(/^\/api\/v1\/personas\/(\w+)\/(.*)$/)
    if (conv) {
      const rest = conv[2]
      if (rest === "conversations") return reply({ status: 200, body: { sessions: [{ id: "c9", title: "Relevés", live: false }, { id: "c8", title: "Autre", live: false }] } })
      if (rest.startsWith("tools")) return reply({ status: 200, body: { persona: conv[1], root: "/r", tools: [], conversation: null } })
      if (rest === "models") return reply({ status: 200, body: { models: [] } })
      if (rest.endsWith("/events")) return reply({ status: 200, sse: "" })
      if (/^conversations\/\w+$/.test(rest)) return reply({ status: 200, body: { session_id: rest.slice(14), actor_state: "stopped", agent: conv[1], model: null, current_seq: 0, read_only: false } })
    }
    return reply({ status: 404, body: { code: "not_found" } })
  }))
  return l
}

const settle = () => act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)) })
async function open(hash: string) {
  location.hash = hash
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
}
const posts = () => calls.filter((c) => c.method === "POST")

beforeEach(() => { location.hash = ""; Element.prototype.getAnimations ??= () => [] })
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.useRealTimers() })

describe("reminder rules", () => {
  it("converts an amount and its unit to whole minutes from one to a year", () => {
    expect(toMinutes("4", "h")).toBe(240)
    expect(toMinutes("15", "min")).toBe(15)
    expect(toMinutes("1,5", "h")).toBe(90)
    expect(toMinutes("0", "min")).toBeNull()
    expect(toMinutes("1.5", "min")).toBeNull()
    expect(toMinutes("8785", "h")).toBeNull()
    expect(toMinutes("-3", "h")).toBeNull()
    expect(durationFr(15)).toBe("15 min")
    expect(durationFr(90)).toBe("1 h 30")
    expect(durationFr(2880)).toBe("2 j")
    expect(everyFr(15)).toBe("Toutes les 15 min")
    expect(everyFr(60)).toBe("Toutes les heures")
    expect(everyFr(1440)).toBe("Tous les jours")
    expect(everyFr(2880)).toBe("Tous les 2 jours")
  })

  it("builds one request per mode: once in, every, or at an instant", () => {
    expect(reminderRequest(" Relancer ", "in", "4", "h", "")).toEqual({ label: "Relancer", in_minutes: 240 })
    expect(reminderRequest("Eau", "every", "15", "min", "")).toEqual({ label: "Eau", every_minutes: 15 })
    const at = new Date(Date.now() + 86_400_000)
    const local = `${at.getFullYear()}-${String(at.getMonth() + 1).padStart(2, "0")}-${String(at.getDate()).padStart(2, "0")}T09:30`
    expect(reminderRequest("RDV", "at", "", "h", local)).toEqual({ label: "RDV", at: new Date(local).toISOString() })
    expect(reminderRequest("RDV", "at", "", "h", "2020-01-01T09:00")).toBe("Cette date est passée.")
    expect(reminderRequest("", "in", "4", "h", "")).toBe("Donnez un libellé au rappel.")
  })

  it("reads again just after the earliest due reminder, at most every minute", () => {
    const now = Date.parse("2026-12-12T10:00:00Z")
    const at = (s: number) => ({ next_due_at: new Date(now + s * 1000).toISOString() }) as never
    expect(nextDelay([at(10), at(300)], now)).toBe(12_000)
    expect(nextDelay([at(600)], now)).toBe(60_000)
    expect(nextDelay([], now)).toBe(60_000)
    expect(nextDelay([at(-30)], now)).toBe(1_000)
  })

  it("keeps one firing per reminder", () => {
    const n = (id: string, reminder_id: string) => ({ id, reminder_id }) as never
    expect(onePerReminder([n("3", "a"), n("2", "a"), n("1", "b")]).map((x: { id: string }) => x.id)).toEqual(["3", "1"])
    // A message of an app has no reminder: two of them are two firings.
    expect(onePerReminder([n("m2", ""), n("m1", "")]).map((x: { id: string }) => x.id)).toEqual(["m2", "m1"])
  })
})

describe("a message of an app", () => {
  const message = { id: "m7", reminder_id: "", label: "<b>Humeur</b>", text: "Notez https://example.org", fired_at: soon(-60_000), due_at: soon(-60_000), occurrences: 1, created_by: { kind: "app", id: "humeur" }, app: { id: "humeur", title: "Humeur" } }

  it("names the app in Bosco's words and quotes its text as text, then marks it read", async () => {
    let read = false
    host((c) => c.path === "/api/v1/reminder-firings?state=unread" ? { status: 200, body: { firings: read ? [] : [message] } }
      : c.path === "/api/v1/reminder-firings/m7/ack" ? (read = true, { status: 200, body: message }) : undefined)
    await open("aujourdhui")
    const card = await screen.findByRole("article", { name: "Message de l’app Humeur" })
    const quote = card.querySelector("blockquote")!
    expect(quote.textContent).toBe("<b>Humeur</b>Notez https://example.org")
    expect(quote.querySelector("a, img, button")).toBeNull()
    expect(card.textContent).not.toContain("Rappel")
    // The slash matters: an address without one names a kept page, and answers that there is none.
    expect(within(card).getByRole("link", { name: "ouvrir sa page" }).getAttribute("href")).toBe("#page/humeur/")
    await act(async () => { fireEvent.click(within(card).getByRole("button", { name: /Marquer comme lu/ })) })
    await settle()
    expect(posts().map((c) => c.path)).toEqual(["/api/v1/reminder-firings/m7/ack"])
  })
})

describe("Aujourd’hui", () => {
  it("counts each unread firing once, never a reminder still to come, and links a persona's to its conversation", async () => {
    host((c, l) => (c.path === "/api/v1/reminder-firings?state=unread" ? { status: 200, body: { firings: [...l.firings, { ...l.firings[0], id: "38" }] } } : undefined))
    await open("aujourdhui")
    expect(await screen.findByRole("heading", { level: 1, name: "3 choses vous attendent." })).toBeTruthy()
    expect(within(screen.getByRole("navigation", { name: "Vues" })).getByRole("link", { name: /Aujourd’hui/ }).textContent).toBe("Aujourd’hui3, 3 pour vous")
    const firings = [...document.querySelectorAll("[data-firing-id]")].map((n) => n.getAttribute("data-firing-id"))
    expect(firings).toEqual(["41", "40", "39"])
    const water = document.querySelector<HTMLElement>('[data-firing-id="41"]')!
    expect(within(water).getByText("· revenu 3 fois sans être lu")).toBeTruthy()
    expect(within(water).getByText("Posé par vous")).toBeTruthy()
    const creche = document.querySelector<HTMLElement>('[data-firing-id="40"]')!
    expect(within(creche).getByRole("link", { name: "ouvrir la conversation" }).getAttribute("href")).toBe("#conversation/budget/c9")
    expect(screen.queryByText("Vérifier le relevé")).toBeNull()
    expect(posts()).toEqual([])
  })

  it("marks a firing read without stopping its reminder, and stops the reminder without reading the firing", async () => {
    host()
    await open("aujourdhui")
    const water = () => document.querySelector<HTMLElement>('[data-firing-id="41"]')
    fireEvent.click(within(water()!).getByRole("button", { name: "Arrêter le rappel : Arroser les plantes" }))
    await settle()
    expect(posts().map((c) => [c.path, c.headers["x-bosco-request"], c.body])).toEqual([["/api/v1/reminders/t-water/cancel", "1", null]])
    // The firing stays unread, its stop button gone with the reminder.
    expect(water()).toBeTruthy()
    expect(within(water()!).queryByRole("button", { name: /Arrêter/ })).toBeNull()
    fireEvent.click(within(water()!).getByRole("button", { name: "Marquer comme lu : Arroser les plantes" }))
    await settle()
    expect(posts().map((c) => c.path)).toEqual(["/api/v1/reminders/t-water/cancel", "/api/v1/reminder-firings/41/ack"])
    expect(water()).toBeNull()
    expect(screen.getByRole("heading", { level: 1, name: "2 choses vous attendent." })).toBeTruthy()
  })

  it("shows a firing fired while the page is open, without reading the tasks again", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "Date"] })
    const l = host()
    l.firings.length = 0
    l.reminders[0].next_due_at = soon(5_000)
    location.hash = "aujourdhui"
    vi.resetModules()
    const { App } = await import("../app")
    render(<App />)
    const tick = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms) })
    await tick(0); await tick(0); await tick(0)
    expect(screen.getByRole("heading", { level: 1, name: "Rien ne vous attend." })).toBeTruthy()
    const reads = (path: string) => calls.filter((c) => c.path.startsWith(path)).length
    const tasks = reads("/api/v1/tasks")
    // The server fires it on its own clock; the page reads again shortly after its due time.
    l.firings.push({ id: "50", reminder_id: "t-water", label: "Arroser les plantes", due_at: soon(5_000), fired_at: soon(5_000), occurrences: 1, created_by: { kind: "owner" } })
    await tick(7_500)
    expect(screen.getByRole("heading", { level: 1, name: "1 chose vous attend." })).toBeTruthy()
    expect(reads("/api/v1/reminder-firings")).toBe(2)
    expect(reads("/api/v1/tasks")).toBe(tasks)
  })

  it("keeps the tasks and cards when the reminders cannot be read", async () => {
    host((c) => (c.path.startsWith("/api/v1/reminders") || c.path.startsWith("/api/v1/reminder-firings") ? { status: 500, body: { code: "internal" } } : undefined))
    await open("aujourdhui")
    expect(await screen.findByRole("heading", { level: 1, name: "Rien ne vous attend." })).toBeTruthy()
    expect(screen.getByText(/Rappels non relus \(internal\)/)).toBeTruthy()
  })
})

describe("Travail", () => {
  it("lists the active reminders and sets one from minutes or hours, once or repeating", async () => {
    host()
    await open("taches")
    const panel = await waitFor(() => document.querySelector<HTMLElement>('[data-section="reminders"]')!)
    await waitFor(() => expect(within(panel).getAllByRole("listitem").map((li) => li.getAttribute("data-reminder-id"))).toEqual(["t-water", "t-budget"]))
    expect(within(panel).getByText(/Toutes les 15 min · dans 10 min/)).toBeTruthy()
    expect(within(panel).getByText(/Une fois · dans 4 h .* posé par Budget/)).toBeTruthy()
    fireEvent.click(within(panel).getByRole("button", { name: "Nouveau rappel" }))
    const form = within(panel).getByRole("form", { name: "Nouveau rappel" })
    fireEvent.change(within(form).getByLabelText("Rappel"), { target: { value: "Relancer le plombier" } })
    fireEvent.click(within(form).getByRole("button", { name: "Poser le rappel" }))
    await settle()
    expect(JSON.parse(posts()[0].body!)).toEqual({ label: "Relancer le plombier", in_minutes: 240 })
    expect(posts()[0].headers["x-bosco-request"]).toBe("1")
    expect(within(form).getByRole("status").textContent).toMatch(/^Rappel posé : « Relancer le plombier », prochain /)
    fireEvent.change(within(form).getByLabelText("Rappel"), { target: { value: "Boire de l’eau" } })
    fireEvent.change(within(form).getByLabelText("Quand"), { target: { value: "every" } })
    fireEvent.change(within(form).getByLabelText("Durée"), { target: { value: "15" } })
    fireEvent.change(within(form).getByLabelText("Unité"), { target: { value: "min" } })
    fireEvent.click(within(form).getByRole("button", { name: "Poser le rappel" }))
    await settle()
    expect(JSON.parse(posts()[1].body!)).toEqual({ label: "Boire de l’eau", every_minutes: 15 })
    expect(within(form).getByRole("status").textContent).toMatch(/toutes les 15 min/)
    // An amount the server would refuse is said here, and not sent.
    fireEvent.change(within(form).getByLabelText("Rappel"), { target: { value: "Trop court" } })
    fireEvent.change(within(form).getByLabelText("Durée"), { target: { value: "0" } })
    fireEvent.click(within(form).getByRole("button", { name: "Poser le rappel" }))
    await settle()
    expect(posts()).toHaveLength(2)
    expect(within(form).getByRole("alert").textContent).toMatch(/d’une minute à un an/)
  })

  it("says why the server refused a reminder", async () => {
    host((c) => (c.method === "POST" && c.path === "/api/v1/reminders" ? { status: 422, body: { code: "invalid", errors: [{ code: "invalid", path: "active", message: "at most 100 active reminders" }] } } : undefined))
    await open("taches")
    fireEvent.click(await screen.findByRole("button", { name: "Nouveau rappel" }))
    fireEvent.change(screen.getByLabelText("Rappel"), { target: { value: "Encore un" } })
    fireEvent.click(screen.getByRole("button", { name: "Poser le rappel" }))
    await settle()
    expect(screen.getByRole("alert").textContent).toBe("Refusé : at most 100 active reminders.")
  })
})

describe("a conversation's context", () => {
  it("shows only the reminders its persona set in this very conversation", async () => {
    host()
    await open("conversation/budget/c9")
    const context = await screen.findByRole("complementary", { name: "Contexte de la conversation" })
    await waitFor(() => expect([...context.querySelectorAll("[data-firing-id]")].map((n) => n.getAttribute("data-firing-id"))).toEqual(["40"]))
    expect(within(context).getByRole("heading", { name: /En attente de vous/ }).textContent).toBe("En attente de vous1")
    expect(within(within(context).getByRole("list", { name: "Rappels posés dans cette conversation" })).getAllByRole("listitem").map((li) => li.getAttribute("data-reminder-id"))).toEqual(["t-budget"])
    // No user message is made up from it: the transcript holds nothing.
    expect(screen.queryByText("Payer la crèche", { selector: ".msg-captain *" })).toBeNull()
    fireEvent.click(within(context).getByRole("button", { name: "Marquer comme lu : Payer la crèche" }))
    await settle()
    expect(posts().map((c) => c.path)).toEqual(["/api/v1/reminder-firings/40/ack"])
    expect(context.querySelector("[data-firing-id]")).toBeNull()
  })

  it("shows nothing from another conversation of the same persona", async () => {
    host()
    await open("conversation/budget/c8")
    const context = await screen.findByRole("complementary", { name: "Contexte de la conversation" })
    await settle()
    expect(context.querySelector("[data-firing-id], [data-reminder-id]")).toBeNull()
  })
})

describe("a refused gesture on a reminder", () => {
  it.each([
    ["aujourdhui", "Marquer comme lu : Arroser les plantes", "/ack", 404, "not_found", "Ce rappel n’existe plus."],
    ["taches", "Arrêter le rappel : Arroser les plantes", "/cancel", 409, "reminder_not_active", "Ce rappel était déjà terminé ou arrêté."],
  ])("on %s, « %s » says why", async (screenName, name, end, status, code, said) => {
    host((c) => (c.path.endsWith(end) ? { status, body: { code, errors: [] } } : undefined))
    await open(screenName)
    fireEvent.click((await screen.findAllByRole("button", { name }))[0])
    await settle()
    expect(screen.getByRole("alert").textContent).toBe(said)
  })
})

it.each([["aujourdhui", "Marquer comme lu : Arroser les plantes", "/ack"], ["taches", "Arrêter le rappel : Arroser les plantes", "/cancel"]])(
  "on %s, after a lost reply, « %s » says it may be done", async (screenName, name, end) => {
    host((c) => { if (c.path.endsWith(end)) throw new TypeError("network"); return undefined })
    await open(screenName)
    fireEvent.click((await screen.findAllByRole("button", { name }))[0])
    await settle()
    expect(screen.getByRole("alert").textContent).toContain("c’est peut-être déjà fait")
    expect(screen.getByRole("alert").textContent).not.toMatch(/Non /)
  })
