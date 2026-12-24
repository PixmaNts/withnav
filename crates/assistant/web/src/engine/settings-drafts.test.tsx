// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"

/**
 * The Coordinator's settings_draft results (crates/assistant/src/settings_tools.rs) in its conversation: reviewed as
 * before and after, dismissed without a write, or saved by the owner's one press on the Administration page's own
 * route, at the revision the draft was made on. A fake host serves synthetic data only.
 */
type Call = { method: string; path: string; body: string | null }
let calls: Call[] = []
/** The revision each document is at now, moved by a save here or elsewhere. */
let revision: Record<string, string | number> = {}

const line = (name: string, before: string, after: string) => ({ name, before, after })
const draft = (document: string, title: string, changes: Record<string, unknown>, lines: unknown[], extra: Record<string, unknown> = {}) => ({
  draft: { document, title, base_revision: document === "retention" ? 3 : "r1", changes, lines, applies: "tout de suite", warnings: [], runs: null, ...extra },
  saved: false,
  next: "Nothing is changed.",
})
const WARNING = "Le détail de 4 exécutions terminées sera effacé définitivement dès l’enregistrement."
const DRAFTS: Record<string, unknown> = {
  settings: draft("settings", "Réglages", { quiet_end: "07:00", total: 2 }, [line("Heures calmes", "22:00 à 08:00", "22:00 à 07:00"), line("Tâches automatiques : Au total à la fois", "4", "2")], { applies: "au prochain démarrage de Bosco" }),
  timezone: draft("timezone", "Fuseau horaire", { timezone: "Asia/Tokyo" }, [line("Fuseau horaire", "Europe/Paris", "Asia/Tokyo")]),
  conversations: draft("conversations", "Conversations", { chunk_tokens: 30000 }, [line("Taille des morceaux à résumer (tokens)", "Par défaut (24000)", "30000")]),
  retention: draft("retention", "Conservation des exécutions", { days: 7 }, [line("Après combien de jours", "90", "7")], { warnings: [WARNING], runs: 4 }),
  backups: draft("backups", "Sauvegarde", { keep: 2 }, [line("Sauvegardes : Nombre gardé", "7", "2")]),
  memory: draft("memory", "Mémoire", { learn: false }, [line("Apprendre de mes conversations", "Activé", "Désactivé")]),
}

const frame = (seq: number, kind: string, payload: unknown) => `id: ${seq}\ndata: ${JSON.stringify({ seq, kind, ts: "2026-12-12T08:00:00Z", payload })}\n\n`
function events() {
  let seq = 2
  return [
    frame(0, "session.start", { agent: "coordinator", model: "mock/mock-model" }),
    frame(1, "turn.start", { turn_id: "t1" }),
    ...Object.entries(DRAFTS).flatMap(([id, output]) => [
      frame(seq++, "tool.pre_call", { turn_id: "t1", tool_call_id: id, name: "settings_draft", args: {} }),
      frame(seq++, "tool.post_call", { turn_id: "t1", tool_call_id: id, name: "settings_draft", status: "ok", output: JSON.stringify(output) }),
    ]),
    frame(seq, "turn.end", { turn_id: "t1", outcome: "done" }),
  ].join("")
}

const documents = () => ({
  "/api/v1/admin/settings": { revision: revision.settings, applies: "restart", telegram: { quiet_start: "22:00", quiet_end: "08:00", notify_enabled: true, max_per_hour: 6, web_url: "https://bosco.example", digest_at: "08:00" }, auto_tasks: { per_persona: 2, total: 4, per_hour: 6 } },
  "/api/v1/admin/timezone": { revision: revision.timezone, timezone: "Europe/Paris", zones: [], differing: [] },
  "/api/v1/admin/conversations": { revision: revision.conversations, review: "off", compaction_writer: "metacognition", chunk_tokens: 24000, chunk_tokens_min: 20000, defaults: {}, set: ["review"], problems: [] },
  "/api/v1/admin/retention": { revision: revision.retention, enabled: true, days: 90, erased_runs: 0, last_purge: null, suspended: null },
  "/api/v1/admin/backups": { directory: "/b", backups: [], not_included: [], automatic: { revision: revision.backups, enabled: true, at: "03:00", keep: 7 } },
  "/api/v1/memory": { lessons: [], personas: [], settings: { revision: revision.memory, learn: true, read: true, rest_minutes: 20 }, fault: null, usage: null },
}) as Record<string, unknown>

type Put = (path: string) => Response | null
function host(put: Put = () => null) {
  calls = []
  revision = { settings: "r1", timezone: "r1", conversations: "r1", retention: 3, backups: "r1", memory: "r1" }
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const c: Call = { method: init?.method ?? "GET", path: url.pathname, body: typeof init?.body === "string" ? init.body : null }
    calls.push(c)
    const json = (status: number, body: unknown, problem = false) => new Response(JSON.stringify(body), { status, headers: { "content-type": problem ? "application/problem+json" : "application/json" } })
    const p = url.pathname
    if (c.method === "PUT") {
      const refused = put(p)
      if (refused) return refused
      const id = p.split("/").pop()!
      revision[id] = id === "retention" ? 4 : "r2"
      return json(200, documents()[p === "/api/v1/admin/memory" ? "/api/v1/memory" : p])
    }
    if (p in documents()) return json(200, documents()[p])
    if (p === "/api/v1/session") return json(200, { via: "cookie" })
    if (p === "/api/v1/tasks" || p === "/api/v1/cards") return json(200, { items: [], watermark: 0 })
    if (p === "/api/v1/timers") return json(200, { timers: [] })
    if (p === "/api/v1/notices") return json(200, { notices: [] })
    if (p === "/api/v1/personas") return json(200, { personas: [{ id: "coordinator" }] })
    const m = p.match(/^\/api\/v1\/personas\/([^/]+)\/(.*)$/)
    if (!m) return json(404, { code: "not_found" }, true)
    const [, persona, rest] = m
    if (rest === "conversations") return json(200, { sessions: [{ id: "c1", title: "Réglages", live: false }] })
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
async function open() {
  location.hash = "conversation/coordinator/c1"
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
}
/** The page holds French punctuation to its line with non-breaking spaces: read as plain text. */
const said = (e: Element | null | undefined) => e?.textContent?.replace(/\u00a0/g, " ")
const writes = () => calls.filter((c) => c.method !== "GET").map((c) => ({ path: c.path, body: JSON.parse(c.body!) }))
async function item(call: string) {
  const ctx = await screen.findByRole("complementary", { name: "Contexte de la conversation" })
  return waitFor(() => { const el = ctx.querySelector<HTMLElement>(`[data-settings-draft-call="${call}"]`); expect(el).toBeTruthy(); return el! })
}
async function sheetOf(call: string) {
  fireEvent.click(await item(call))
  await settle()
  return document.querySelector<HTMLElement>(`[data-section="settings-draft-sheet"] article[data-settings-draft-call="${call}"]`)!
}
const button = (sheet: HTMLElement, action: string) => sheet.querySelector<HTMLButtonElement>(`[data-action="${action}"]`)
const press = async (sheet: HTMLElement) => { fireEvent.click(button(sheet, "settings-draft-save")!); await settle() }

beforeEach(() => { location.hash = ""; localStorage.clear(); Element.prototype.getAnimations ??= () => [] })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("settings drafts in the Coordinator's conversation", () => {
  it("shows only what changes, before and after, what waits and what is lost, and writes nothing", async () => {
    host()
    await open()
    expect(said(await item("settings"))).toBe("Réglages proposés : RéglagesÀ vérifier")
    const sheet = await sheetOf("settings")
    expect([...sheet.querySelectorAll("dl > div")].map(said)).toEqual([
      "Heures calmesAvant : 22:00 à 08:00Après : 22:00 à 07:00",
      "Tâches automatiques : Au total à la foisAvant : 4Après : 2",
    ])
    expect(said(sheet)).toContain("S’applique : au prochain démarrage de Bosco")
    expect(sheet.textContent).not.toMatch(/quiet_|\{/)
    fireEvent.click(document.querySelector('[data-action="settings-draft-close"]')!)
    expect(said(await sheetOf("retention"))).toContain(WARNING)
    expect(writes()).toEqual([])
  })

  it.each([
    ["settings", "/api/v1/admin/settings", { revision: "r1", telegram: { quiet_start: "22:00", quiet_end: "07:00", notify_enabled: true, max_per_hour: 6, web_url: "https://bosco.example", digest_at: "08:00" }, auto_tasks: { per_persona: 2, total: 2, per_hour: 6 } }],
    ["timezone", "/api/v1/admin/timezone", { revision: "r1", timezone: "Asia/Tokyo" }],
    ["conversations", "/api/v1/admin/conversations", { revision: "r1", review: "off", compaction_writer: null, chunk_tokens: 30000, confirm_review: false }],
    ["retention", "/api/v1/admin/retention", { revision: 3, enabled: true, days: 7, confirmed_runs: 4 }],
    ["backups", "/api/v1/admin/backups", { revision: "r1", enabled: true, at: "03:00", keep: 2 }],
    ["memory", "/api/v1/admin/memory", { revision: "r1", learn: false, read: true }],
  ])("saves %s by the page's route at the revision read, once, also after a reload", async (id, path, body) => {
    host()
    await open()
    const sheet = await sheetOf(id)
    const save = button(sheet, "settings-draft-save")!
    fireEvent.click(save)
    fireEvent.click(save)
    await settle()
    expect(writes()).toEqual([{ path, body }])
    expect(said(sheet.querySelector('[role="status"]'))).toMatch(/^Enregistré/)
    expect(button(sheet, "settings-draft-save")).toBeNull()
    cleanup()
    await open()
    const again = await sheetOf(id)
    expect(said(again.querySelector('[role="status"]'))).toBe("Déjà enregistré depuis cette page.")
    expect(button(again, "settings-draft-save")).toBeNull()
    expect(writes()).toHaveLength(1)
  })

  it("says a draft made before another change is no longer current, and does not save it", async () => {
    host()
    revision.backups = "r9"
    await open()
    const sheet = await sheetOf("backups")
    expect(said(sheet.querySelector('[role="alert"]'))).toBe("Ces réglages ont changé depuis cette proposition : elle ne peut plus être enregistrée. Demandez-en une autre au Coordinateur.")
    expect(button(sheet, "settings-draft-save")!.disabled).toBe(true)
    expect(writes()).toEqual([])
  })

  it("says so when the save is refused for a change made meanwhile", async () => {
    host(() => new Response(JSON.stringify({ code: "settings_changed" }), { status: 409, headers: { "content-type": "application/problem+json" } }))
    await open()
    const sheet = await sheetOf("timezone")
    await press(sheet)
    expect(said(sheet.querySelector('[role="status"]'))).toBe("Refusé : ces réglages ont changé depuis cette proposition. Rien n’a été enregistré ; demandez-en une autre au Coordinateur.")
  })

  it("never sends again a save whose answer was lost", async () => {
    host(() => new Response("", { status: 502 }))
    await open()
    const sheet = await sheetOf("settings")
    await press(sheet)
    expect(said(sheet.querySelector('[role="status"]'))).toBe("Résultat inconnu : l’enregistrement a peut-être eu lieu. Il n’est pas renvoyé ; vérifiez dans Administration.")
    expect(button(sheet, "settings-draft-save")).toBeNull()
  })

  it("saves nothing when more runs would be erased than the sheet said", async () => {
    host(() => new Response(JSON.stringify({ code: "retention_unconfirmed", errors: [{ message: "6" }] }), { status: 409, headers: { "content-type": "application/problem+json" } }))
    await open()
    const sheet = await sheetOf("retention")
    await press(sheet)
    expect(said(sheet.querySelector('[role="status"]'))).toBe("Rien n’a été enregistré : ce sont maintenant 6 exécutions qui seraient effacées. Demandez une nouvelle proposition au Coordinateur.")
  })

  it("dismisses without a write", async () => {
    host()
    await open()
    fireEvent.click(button(await sheetOf("memory"), "settings-draft-dismiss")!)
    await settle()
    expect(said(await item("memory"))).toBe("Réglages proposés : MémoireÉcarté")
    expect(writes()).toEqual([])
  })

  it("says to check a draft until its revision was read, then what it is", async () => {
    host()
    await open()
    revision.backups = "r9"
    expect(said(await item("backups"))).toBe("Réglages proposés : SauvegardeÀ vérifier")
    for (const call of ["backups", "memory"]) {
      await sheetOf(call)
      fireEvent.click(document.querySelector('[data-action="settings-draft-close"]')!)
    }
    expect(said(await item("backups"))).toBe("Réglages proposés : SauvegardePlus à jour")
    expect(said(await item("memory"))).toBe("Réglages proposés : MémoireÀ relire")
  })

  it("never leaves a French punctuation mark free to begin a line", async () => {
    host()
    await open()
    const panel = () => document.querySelector('[data-section="settings-draft-sheet"]')!
    const sheet = await sheetOf("retention")
    expect(panel().textContent).toContain("Avant\u00a0: ")
    expect(panel().textContent! + (await item("retention")).textContent).not.toMatch(/ [;:!?»]|« /)
    await press(sheet)
    expect(panel().textContent).not.toMatch(/ [;:!?»]|« /)
  })

  it.each(["settings", "timezone", "conversations", "retention", "backups", "memory"])(
    "calls unknown a save of %s that failed after it may have been written", async (id) => {
      host(() => new Response(JSON.stringify({ code: "internal" }), { status: 500, headers: { "content-type": "application/problem+json" } }))
      await open()
      const sheet = await sheetOf(id)
      await press(sheet)
      expect(said(sheet.querySelector('[role="status"]'))).toContain("Résultat inconnu")
    })

  it.each(["settings", "timezone", "conversations", "retention", "backups", "memory"])(
    "calls unknown a save of %s answered with a success that cannot be read", async (id) => {
      host(() => new Response("<html>", { status: 200, headers: { "content-type": "text/html" } }))
      await open()
      const sheet = await sheetOf(id)
      await press(sheet)
      expect(said(sheet.querySelector('[role="status"]'))).toBe("Résultat inconnu : l’enregistrement a peut-être eu lieu. Il n’est pas renvoyé ; vérifiez dans Administration.")
      expect(button(sheet, "settings-draft-save")).toBeNull()
    })
})
