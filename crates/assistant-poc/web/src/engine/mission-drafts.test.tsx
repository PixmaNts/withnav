// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"

/**
 * The Coordinator's mission_draft results (crates/assistant/src/mission_tools.rs) in its conversation: offered in the
 * context, reviewed in the existing mission form, dismissed without a write, or scheduled by the owner's one press on
 * « Programmer la mission ». A fake host serves synthetic data only.
 */
type Call = { method: string; path: string; body: string | null }
let calls: Call[] = []

const NOW = Date.now()
/** An instant two days ahead written in +01:00 with seconds, as the model may give one. */
const AT = (() => { const d = new Date(Math.floor((NOW + 2 * 86_400_000) / 1000) * 1000 + 3_600_000 + 7_000); return `${d.toISOString().slice(0, 19)}+01:00` })()
const GOAL = "Vérifie ma liste de courses"

const draftOutput = (mission: Record<string, unknown>, extra: Record<string, unknown> = {}) => ({
  draft: {
    kind: "mission", status: "not_scheduled", mission,
    schedule: { kind: mission.every_minutes ? "every" : "once", every_minutes: mission.every_minutes ?? null, relative_to_save: mission.at === undefined, first_due_if_saved_now: AT },
    // A path the page must never follow: the owner's save always goes to /api/v1/missions.
    save: { method: "POST", path: "/api/v1/personas/coordinator/evil", body: mission },
    ...extra,
  },
  saved: false,
  note: "Nothing is scheduled yet: the owner reviews this mission and saves it.",
})
const DRAFTS: [string, string, unknown][] = [
  ["d-once", "ok", draftOutput({ persona: "shopper", goal: GOAL, title: GOAL, in_minutes: 240 })],
  ["d-every", "ok", draftOutput({ persona: "shopper", goal: "Relève les prix", title: "Prix", every_minutes: 15 })],
  ["d-first", "ok", draftOutput({ persona: "veille", goal: "Lis le rapport", title: "Rapport", in_minutes: 30, every_minutes: 60 })],
  ["d-at-every", "ok", draftOutput({ persona: "shopper", goal: "Compare", title: "Compare", at: AT, every_minutes: 1440 })],
  ["d-at", "ok", draftOutput({ persona: "shopper", goal: "Compare une fois", title: "Compare une fois", at: AT })],
  // Not offered: an unknown field, and a refused call.
  ["d-extra", "ok", draftOutput({ persona: "shopper", goal: "x", title: "x", in_minutes: 5, run: true })],
  ["d-refused", "error", { saved: false, errors: [{ path: "persona", message: "no persona \"nobody\"" }] }],
]

const frame = (seq: number, kind: string, payload: unknown) => `id: ${seq}\ndata: ${JSON.stringify({ seq, kind, ts: "2026-12-12T08:00:00Z", payload })}\n\n`
function events() {
  let seq = 2
  return [
    frame(0, "session.start", { agent: "coordinator", model: "mock/mock-model" }),
    frame(1, "turn.start", { turn_id: "t1" }),
    ...DRAFTS.flatMap(([id, status, output]) => [
      frame(seq++, "tool.pre_call", { turn_id: "t1", tool_call_id: id, name: "mission_draft", args: {} }),
      frame(seq++, "tool.post_call", { turn_id: "t1", tool_call_id: id, name: "mission_draft", status, output: JSON.stringify(output) }),
    ]),
    frame(seq, "turn.end", { turn_id: "t1", outcome: "done" }),
  ].join("")
}

type Post = (body: Record<string, unknown>) => Response | Promise<Response>
const created: Post = (b) => new Response(JSON.stringify({ ...b, id: "m-made", title: b.title, kind: b.every_minutes ? "every" : "once", state: "active", next_due_at: new Date(NOW + 240 * 60_000).toISOString(), created_at: new Date(NOW).toISOString() }), { status: 201, headers: { "content-type": "application/json" } })

function host(post: Post = created) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const c: Call = { method: init?.method ?? "GET", path: url.pathname + url.search, body: typeof init?.body === "string" ? init.body : null }
    calls.push(c)
    const json = (status: number, body: unknown, problem = false) => new Response(JSON.stringify(body), { status, headers: { "content-type": problem ? "application/problem+json" : "application/json" } })
    const p = url.pathname
    if (c.method === "POST" && p === "/api/v1/missions") return post(JSON.parse(c.body!))
    if (c.method !== "GET") return json(404, { code: "not_found" }, true)
    if (p === "/api/v1/session") return json(200, { via: "cookie" })
    if (p === "/api/v1/tasks" || p === "/api/v1/cards") return json(200, { items: [], watermark: 0 })
    if (p === "/api/v1/timers") return json(200, { timers: [] })
    if (p === "/api/v1/notices") return json(200, { notices: [] })
    if (p === "/api/v1/missions") return json(200, { missions: [] })
    if (p === "/api/v1/personas") return json(200, { personas: ["coordinator", "shopper", "veille"].map((id) => ({ id })) })
    const m = p.match(/^\/api\/v1\/personas\/([^/]+)\/(.*)$/)
    if (!m) return json(404, { code: "not_found" }, true)
    const [, persona, rest] = m
    if (rest === "conversations") return json(200, { sessions: [{ id: "c1", title: "Missions", live: false }] })
    if (rest === "conversations/c1/events") return new Response(events(), { status: 200, headers: { "content-type": "text/event-stream" } })
    if (rest.endsWith("/events")) return new Response("", { status: 200, headers: { "content-type": "text/event-stream" } })
    if (/^conversations\/\w+$/.test(rest)) return json(200, { session_id: rest.slice(14), actor_state: "stopped", agent: persona, model: "mock/mock-model", current_seq: 30, read_only: false })
    if (rest.startsWith("tools")) return json(200, { persona, root: "/r", tools: [], conversation: null })
    if (rest === "models") return json(200, { models: [] })
    if (rest.startsWith("memory")) return json(200, { persona, enabled: false, facts: [] })
    return json(404, { code: "not_found" }, true)
  }))
}

const settle = () => act(async () => { for (let i = 0; i < 10; i++) await new Promise((r) => setTimeout(r, 0)) })
async function open(hash = "conversation/coordinator/c1") {
  location.hash = hash
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
}
const writes = () => calls.filter((c) => c.method !== "GET")
const context = () => screen.findByRole("complementary", { name: "Contexte de la conversation" })
async function item(call: string) {
  const ctx = await context()
  return waitFor(() => { const el = ctx.querySelector<HTMLElement>(`[data-mission-draft-call="${call}"]`); expect(el).toBeTruthy(); return el! })
}
async function sheetOf(call: string) {
  fireEvent.click(await item(call))
  return waitFor(() => { const el = document.querySelector<HTMLElement>(`[data-section="mission-draft-sheet"] [data-mission-draft-call="${call}"]`); expect(el).toBeTruthy(); return el! })
}
const field = (sheet: HTMLElement, id: string) => sheet.querySelector<HTMLInputElement & HTMLSelectElement & HTMLTextAreaElement>(`#${id}`)!
const press = async (sheet: HTMLElement) => { fireEvent.click(sheet.querySelector('[data-action="mission-create"]')!); await settle() }
const posted = () => writes().map((c) => ({ path: c.path, body: JSON.parse(c.body!) }))

beforeEach(() => { location.hash = ""; localStorage.clear(); Element.prototype.getAnimations ??= () => [] })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("mission drafts in the Coordinator's conversation", () => {
  it("offers each successful draft as waiting for the owner, declines what the form cannot carry, and writes nothing", async () => {
    host()
    await open()
    const ctx = await context()
    await item("d-once")
    const offered = [...ctx.querySelectorAll('[data-action="mission-draft-open"]')].map((b) => b.getAttribute("data-mission-draft-call"))
    expect(offered).toEqual(["d-once", "d-every", "d-first", "d-at-every", "d-at"])
    expect((await item("d-once")).textContent).toBe(`${GOAL}Mission proposée · Shopper · à relire, rien n’est programmé`)
    const declined = await item("d-extra")
    expect(declined.getAttribute("data-section")).toBe("mission-draft-declined")
    expect(declined.textContent).toMatch(/non reprise.*champ inattendu \(run\)\. Rien n’est programmé/)
    expect(ctx.querySelector('[data-mission-draft-call="d-refused"]')).toBeNull()
    expect(writes()).toEqual([])
  })

  it("opens a one-shot draft in the mission form with exactly its schedule, and schedules it only on the owner's press, once", async () => {
    host()
    await open()
    const sheet = await sheetOf("d-once")
    expect(sheet.querySelector('[data-section="mission-draft-note"]')?.textContent).toMatch(/^Rien n’est programmé : un brouillon ne lance rien par lui-même/)
    expect(sheet.querySelector('[data-section="mission-draft-when"]')?.textContent).toBe("Une fois, 4 h après l’enregistrement")
    expect([field(sheet, "m-persona").value, field(sheet, "m-goal").value, field(sheet, "m-title").value]).toEqual(["shopper", GOAL, GOAL])
    expect([field(sheet, "m-mode").value, field(sheet, "m-amount").value]).toEqual(["in", "4"])
    expect(sheet.querySelector('[data-section="mission-cost"]')?.textContent).toMatch(/un vrai tour de Shopper tourne en arrière-plan.*il peut consommer des jetons\. Un seul tour\./)
    expect(writes()).toEqual([])
    await press(sheet)
    // The fixed owner route, never the draft's path; the delay counts from this save.
    expect(posted()).toEqual([{ path: "/api/v1/missions", body: { persona: "shopper", goal: GOAL, title: GOAL, in_minutes: 240 } }])
    const done = await waitFor(() => { const el = sheet.querySelector<HTMLElement>('[data-section="mission-draft-outcome"]'); expect(el).toBeTruthy(); return el! })
    expect(done.getAttribute("data-outcome")).toBe("scheduled")
    expect(done.textContent).toMatch(/^Mission programmée, premier tour /)
    expect(done.querySelector('[data-action="mission-draft-travail"]')?.getAttribute("href")).toBe("#taches")
    expect(sheet.querySelector('[data-action="mission-create"]')).toBeNull()
    // Treated, out of the waiting list; a reload never offers it again.
    expect((await item("d-once")).getAttribute("data-mission-draft-state")).toBe("scheduled")
    cleanup()
    await open()
    const again = await sheetOf("d-once")
    expect(again.querySelector('[data-section="mission-draft-outcome"]')?.getAttribute("data-outcome")).toBe("scheduled")
    expect(again.querySelector('[data-action="mission-create"]')).toBeNull()
    // Still the one POST of the owner's press.
    expect(writes()).toHaveLength(1)
  })

  it("keeps a repetition's separate first firing, warns of the turns per day, and sends it as drafted", async () => {
    host()
    await open()
    const sheet = await sheetOf("d-first")
    expect(sheet.querySelector('[data-section="mission-draft-when"]')?.textContent).toBe("Toutes les heures, jusqu’à arrêt ; premier tour 30 min après l’enregistrement")
    expect([field(sheet, "m-mode").value, field(sheet, "m-amount").value, field(sheet, "m-first").value, field(sheet, "m-first-amount").value]).toEqual(["every", "1", "in", "30"])
    expect(sheet.querySelector('[data-section="mission-repeat"]')?.textContent).toBe("Tour répété toutes les 1 h, soit jusqu’à 24 tours par jour, jusqu’à ce que vous l’arrêtiez ; le premier tour vient 30 min après l’enregistrement.")
    await press(sheet)
    expect(posted()).toEqual([{ path: "/api/v1/missions", body: { persona: "veille", goal: "Lis le rapport", title: "Rapport", in_minutes: 30, every_minutes: 60 } }])
  })

  it("sends a plain repetition with no first firing of its own", async () => {
    host()
    await open()
    const sheet = await sheetOf("d-every")
    expect([field(sheet, "m-mode").value, field(sheet, "m-amount").value, field(sheet, "m-first").value]).toEqual(["every", "15", "period"])
    expect(sheet.querySelector('[data-section="mission-repeat"]')?.textContent).toMatch(/toutes les 15 min, soit jusqu’à 96 tours par jour.*le premier tour vient après une période\./)
    await press(sheet)
    expect(posted()).toEqual([{ path: "/api/v1/missions", body: { persona: "shopper", goal: "Relève les prix", title: "Prix", every_minutes: 15 } }])
  })

  it("sends a drafted instant exactly as written, offset and seconds included, as a one-shot or a repetition's start", async () => {
    host()
    await open()
    const once = await sheetOf("d-at")
    expect(field(once, "m-mode").value).toBe("at")
    expect(once.querySelector('[data-section="timing-exact"]')?.textContent).toContain(AT)
    await press(once)
    fireEvent.click(document.querySelector('[data-action="mission-draft-close"]')!)
    await settle()
    const every = await sheetOf("d-at-every")
    expect([field(every, "m-mode").value, field(every, "m-first").value]).toEqual(["every", "at"])
    expect(every.querySelector('[data-section="timing-exact"]')?.textContent).toContain(AT)
    await press(every)
    expect(posted().map((p) => p.body)).toEqual([
      { persona: "shopper", goal: "Compare une fois", title: "Compare une fois", at: AT },
      { persona: "shopper", goal: "Compare", title: "Compare", at: AT, every_minutes: 1440 },
    ])
  })

  it("lets the owner change the draft before sending, and sends what the form shows", async () => {
    host()
    await open()
    const sheet = await sheetOf("d-every")
    fireEvent.change(field(sheet, "m-persona"), { target: { value: "veille" } })
    fireEvent.change(field(sheet, "m-amount"), { target: { value: "2" } })
    fireEvent.change(sheet.querySelector('[aria-label="Unité"]')!, { target: { value: "h" } })
    await press(sheet)
    expect(posted()[0].body).toEqual({ persona: "veille", goal: "Relève les prix", title: "Prix", every_minutes: 120 })
  })

  it("dismisses a draft without any write, and never offers it again", async () => {
    host()
    await open()
    const sheet = await sheetOf("d-every")
    fireEvent.click(sheet.querySelector('[data-action="mission-draft-dismiss"]')!)
    await settle()
    expect(document.querySelector('[data-section="mission-draft-sheet"]')).toBeNull()
    expect((await item("d-every")).getAttribute("data-mission-draft-state")).toBe("dismissed")
    expect((await item("d-every")).closest("section")?.querySelector("h2")?.textContent).toBe("Missions proposées traitées")
    cleanup()
    await open()
    expect((await item("d-every")).getAttribute("data-mission-draft-state")).toBe("dismissed")
    expect(writes()).toEqual([])
  })

  it("never sends again after an unknown outcome, here or after a reload", async () => {
    host(() => Promise.reject(new TypeError("network")))
    await open()
    const sheet = await sheetOf("d-once")
    await press(sheet)
    const out = await waitFor(() => { const el = sheet.querySelector<HTMLElement>('[data-section="mission-draft-outcome"]'); expect(el).toBeTruthy(); return el! })
    expect(out.getAttribute("data-outcome")).toBe("unknown")
    expect(out.textContent).toMatch(/elle a peut-être été programmée\. Elle n’est pas renvoyée d’ici/)
    expect(sheet.querySelector('[data-action="mission-create"]')).toBeNull()
    cleanup()
    await open()
    const again = await sheetOf("d-once")
    expect(again.querySelector('[data-section="mission-draft-outcome"]')?.getAttribute("data-outcome")).toBe("unknown")
    expect(writes()).toHaveLength(1)
  })

  it("reads a send the page left under way as unknown, never sending it", async () => {
    localStorage.setItem("assistant.mission-drafts", JSON.stringify({ "c1:d-once": { outcome: "sending" } }))
    host()
    await open()
    const sheet = await sheetOf("d-once")
    expect(sheet.querySelector('[data-section="mission-draft-outcome"]')?.getAttribute("data-outcome")).toBe("unknown")
    expect(writes()).toEqual([])
  })

  it("keeps the form and the owner's edits after a refusal, which schedules nothing", async () => {
    host(() => new Response(JSON.stringify({ code: "invalid", errors: [{ path: "persona", message: "no persona \"veille\"" }] }), { status: 422, headers: { "content-type": "application/problem+json" } }))
    await open()
    const sheet = await sheetOf("d-first")
    await press(sheet)
    expect(within(sheet).getByRole("alert", { hidden: true }).textContent).toBe("Refusée : Persona — no persona \"veille\".")
    expect(field(sheet, "m-first-amount").value).toBe("30")
    expect((await item("d-first")).getAttribute("data-mission-draft-state")).toBe("open")
    expect(writes()).toHaveLength(1)
  })
})
