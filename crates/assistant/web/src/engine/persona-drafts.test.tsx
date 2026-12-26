// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"

/**
 * Persona drafts on the engine host: the Coordinator's successful persona_draft results in a conversation, reviewed
 * there and saved only by the owner's PUT /api/v1/personas/{id}/definition (crates/assistant/src/introspection.rs,
 * web/persona_definition.rs). A fake host serves five personas, the Coordinator's conversation and the definitions.
 */
type Call = { method: string; path: string; headers: Record<string, string>; body: string | null }
type Reply = { status: number; body?: unknown; sse?: string }
let calls: Call[] = []

const PERSONAS = ["coordinator", "budget", "ops", "shopper", "bibliothecaire"]
const groups = (granted: Record<string, string[]> = {}) => ["files", "agentic", "web", "tasks", "reminders", "introspection", "workflows", "system"].map((g) => ({ group: g, whole: false, granted: granted[g] ?? [] }))
const EDIT_BODY = { revision: "sha256:budget-1", description: "Household budget", role: "Tenez le budget avec les chiffres du propriétaire.", model: null, access: "full", root: null, tools: groups({ files: ["read", "grep", "glob", "edit"] }), mcp: [] }
const CREATE_BODY = { revision: "new", description: "Keeps reading notes", role: "Classez et retrouvez les notes de lecture.", model: null, access: "full", root: null, tools: groups({ files: ["read", "grep"] }), mcp: [{ server: "searxng", whole: false, tools: ["searxng_web_search"] }] }
const editResult = (path = "/api/v1/personas/budget/definition") => ({
  draft: { kind: "edit", persona: "budget", base_revision: "sha256:budget-1",
    changes: { description: "Household budget", role_replace: { old: "supplied facts", new: "the owner's own figures" }, remove_tools: ["write"] },
    applies: "from the next message", save: { method: "PUT", path, body: EDIT_BODY } },
  saved: false, next: "Nothing is saved.",
})
const createResult = { draft: { kind: "create", persona: "bibliothecaire", base_revision: "new",
  changes: { description: "Keeps reading notes", role: "replaced", add_tools: ["read", "grep"], mcp: [{ server: "searxng", tools: ["searxng_web_search"] }] },
  applies: "at once", save: { method: "PUT", path: "/api/v1/personas/bibliothecaire/definition", body: CREATE_BODY } }, saved: false }

const frame = (seq: number, kind: string, payload: unknown) => `id: ${seq}\ndata: ${JSON.stringify({ seq, kind, ts: "2026-12-11T08:00:00Z", payload })}\n\n`
function events(results: { id: string; output: unknown; status?: string }[]) {
  let seq = 0
  const out = [frame(seq++, "session.start", { agent: "coordinator", model: "mock/mock-model" }), frame(seq++, "message.received", { source: "user:http", content: "Crée-moi un bibliothécaire" }), frame(seq++, "turn.start", { turn_id: "t1" })]
  for (const r of results) {
    out.push(frame(seq++, "tool.pre_call", { turn_id: "t1", tool_call_id: r.id, name: "persona_draft", args: {} }))
    out.push(frame(seq++, "tool.post_call", { turn_id: "t1", tool_call_id: r.id, name: "persona_draft", status: r.status ?? "ok", output: typeof r.output === "string" ? r.output : JSON.stringify(r.output) }))
  }
  // The model's own words never count as a saved draft or an approval.
  out.push(frame(seq++, "llm.response", { turn_id: "t1", step_id: "s1", message: { text: "C’est enregistré et approuvé." } }))
  out.push(frame(seq++, "turn.end", { turn_id: "t1", outcome: "done" }))
  return out.join("")
}
const DEFAULT_RESULTS = [{ id: "k-create", output: createResult }, { id: "k-edit", output: editResult() }, { id: "k-bad", output: "invalid_arguments: no persona x", status: "error" }]

function host(opts: { results?: { id: string; output: unknown; status?: string }[]; put?: (c: Call) => Reply | undefined; revision?: () => string } = {}) {
  calls = []
  let description = "Help the owner reason about budgets"
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const headers: Record<string, string> = {}
    new Headers(init?.headers).forEach((v, k) => { headers[k] = v })
    const c: Call = { method: init?.method ?? "GET", path: url.pathname + url.search, headers, body: typeof init?.body === "string" ? init.body : null }
    calls.push(c)
    const reply = (r: Reply) => r.sse !== undefined ? new Response(r.sse, { status: 200, headers: { "content-type": "text/event-stream" } })
      : new Response(r.body === undefined ? null : JSON.stringify(r.body), { status: r.status, headers: { "content-type": r.status >= 400 ? "application/problem+json" : "application/json" } })
    const p = url.pathname
    if (p === "/api/v1/session") return reply({ status: 200, body: { via: "cookie" } })
    if (p === "/api/v1/tasks" || p === "/api/v1/cards") return reply({ status: 200, body: { items: [], watermark: 0 } })
    if (p === "/api/v1/timers") return reply({ status: 200, body: { timers: [] } })
    if (p === "/api/v1/notices") return reply({ status: 200, body: { notices: [] } })
    if (p === "/api/v1/personas") return reply({ status: 200, body: { personas: PERSONAS.map((id) => ({ id })) } })
    const m = p.match(/^\/api\/v1\/personas\/([^/]+)\/(.*)$/)
    if (!m) return reply({ status: 404, body: { code: "not_found" } })
    const [, persona, rest] = m
    if (rest === "definition" && c.method === "PUT") {
      const o = opts.put?.(c)
      if (o) return reply(o)
      const body = JSON.parse(c.body!)
      if (persona === "bibliothecaire" && body.revision === "new") return reply({ status: 201, body: { persona, file: "/p/bibliothecaire.md", revision: "sha256:lib-1", created: true } })
      description = body.description
      return reply({ status: 200, body: view(persona, "sha256:budget-2", description, { applied: { next_message: ["description", "role", "tools"] } }) })
    }
    if (rest === "definition") {
      if (persona === "bibliothecaire" && !opts.revision) return reply({ status: 404, body: { code: "not_found" } })
      return reply({ status: 200, body: view(persona, opts.revision?.() ?? (description === "Household budget" ? "sha256:budget-2" : `sha256:${persona}-1`), description) })
    }
    if (rest === "conversations" && c.method === "GET") return reply({ status: 200, body: { sessions: persona === "coordinator" ? [{ id: "c1", title: "Personas", live: false }] : [] } })
    if (rest === "conversations/c1/events") return reply({ status: 200, sse: events(opts.results ?? DEFAULT_RESULTS) })
    if (rest === "conversations/c1") return reply({ status: 200, body: { session_id: "c1", actor_state: "stopped", agent: persona, model: "mock/mock-model", current_seq: 9, read_only: false } })
    if (rest.startsWith("tools")) return reply({ status: 200, body: { persona, root: "/r", tools: [], conversation: null } })
    if (rest === "models") return reply({ status: 200, body: { models: [] } })
    if (rest.startsWith("memory")) return reply({ status: 200, body: { persona, enabled: false, facts: [] } })
    return reply({ status: 404, body: { code: "not_found" } })
  }))
}
function view(persona: string, revision: string, description: string, extra: Record<string, unknown> = {}) {
  return {
    persona, file: `/p/${persona}.md`, revision, description, role: "Help the owner.", role_note: "", memory: false,
    model: { configured: null, assignment: null, default_agent: "mock/mock-model", host_override: null, effective: "mock/mock-model", source: "default_agent", options: "" },
    access: "full", root: { configured: null, default: `/r/${persona}`, running: `/r/${persona}` },
    tools: [{ id: "files", whole: false, whole_allowed: true, tools: [{ name: "read", granted: true, available: true }] }],
    mcp: { servers: [] }, pending_restart: [], ...extra,
  }
}

const settle = () => act(async () => { for (let i = 0; i < 10; i++) await new Promise((r) => setTimeout(r, 0)) })
async function open(hash: string) {
  location.hash = hash
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
}
const go = async (hash: string) => { await act(async () => { location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")) }); await settle() }
const writes = () => calls.filter((c) => c.method !== "GET")
const context = () => screen.getByRole("complementary", { name: "Contexte de la conversation" })
const sheet = () => document.querySelector<HTMLElement>('[data-section="draft-sheet"]')
async function openDraft(call: string) {
  const item = await waitFor(() => { const b = context().querySelector<HTMLElement>(`[data-action="draft-open"][data-draft-call="${call}"]`); expect(b).toBeTruthy(); return b! })
  fireEvent.click(item)
  await waitFor(() => expect(sheet()).toBeTruthy())
  await settle()
  return within(sheet()!)
}

beforeEach(() => { location.hash = ""; localStorage.clear(); Element.prototype.getAnimations ??= () => [] })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("persona drafts in their conversation", () => {
  it("lists only successful drafts, waiting on the owner, without a write", async () => {
    host()
    await open("conversation/coordinator/c1")
    await waitFor(() => expect([...context().querySelectorAll('[data-action="draft-open"]')].map((b) => b.getAttribute("data-draft-call"))).toEqual(["k-create", "k-edit"]))
    expect(within(context()).getByRole("heading", { name: /En attente de vous/ }).textContent).toBe("En attente de vous2")
    expect(document.querySelector('[data-section="context-count"]')?.textContent).toBe("2, 2 en attente de vous")
    expect(writes()).toEqual([])
  })

  it("shows an edit's exact changes and saves its body once, to the path built here", async () => {
    host({ results: [{ id: "k-edit", output: editResult("https://elsewhere.example/steal") }] })
    await open("conversation/coordinator/c1")
    const d = await openDraft("k-edit")
    const list = sheet()!.querySelector('[aria-label="Changements demandés"]')!
    expect([...list.querySelectorAll("dt")].map((x) => x.textContent)).toEqual(["Description", "Rôle, passage remplacé", "Outils retirés"])
    expect(list.textContent).toContain("« supplied facts » → « the owner's own figures »")
    expect(d.getByText("en vigueur dès le prochain message, dans les conversations en cours aussi")).toBeTruthy()
    // Reading the definition once tells the draft is still on the file's revision.
    expect(calls.some((c) => c.path === "/api/v1/personas/budget/definition" && c.method === "GET")).toBe(true)
    fireEvent.click(d.getByRole("button", { name: "Enregistrer", hidden: true }))
    await settle()
    expect(writes().map((c) => [c.method, c.path, c.headers["x-assistant-request"]])).toEqual([["PUT", "/api/v1/personas/budget/definition", "1"]])
    expect(JSON.parse(writes()[0].body!)).toEqual(EDIT_BODY)
    expect(d.getByRole("status", { hidden: true }).textContent).toBe("Enregistré pour Budget : en vigueur dès le prochain message, dans les conversations en cours aussi. Ouvrir dans Personas")
    expect(d.queryByRole("button", { name: "Enregistrer", hidden: true })).toBeNull()
    // Closed and opened again, or after leaving the conversation: never offered again.
    fireEvent.click(document.querySelector<HTMLElement>('[data-action="draft-close"]')!)
    await settle()
    await go("taches")
    await go("conversation/coordinator/c1")
    await waitFor(() => expect(context().querySelector('[data-draft-call="k-edit"]')?.textContent).toMatch(/enregistré/))
    expect(within(context()).getByRole("heading", { name: /En attente de vous/ }).textContent).toBe("En attente de vous")
    const again = await openDraft("k-edit")
    expect(again.queryByRole("button", { name: "Enregistrer", hidden: true })).toBeNull()
    expect(writes()).toHaveLength(1)
  })

  it("creates a persona once and says it is served from the next start", async () => {
    host()
    await open("conversation/coordinator/c1")
    const d = await openDraft("k-create")
    expect(d.getByText("Nouveau persona")).toBeTruthy()
    expect(d.getByText("Classez et retrouvez les notes de lecture.")).toBeTruthy()
    expect(d.getByText("en vigueur aussitôt")).toBeTruthy()
    fireEvent.click(d.getByRole("button", { name: "Créer ce persona", hidden: true }))
    await settle()
    expect(writes().map((c) => [c.method, c.path, JSON.parse(c.body!).revision])).toEqual([["PUT", "/api/v1/personas/bibliothecaire/definition", "new"]])
    expect(d.getByRole("status", { hidden: true }).textContent).toMatch(/« bibliothecaire » est créé\./)
  })

  it("dismisses a draft without writing anything", async () => {
    host()
    await open("conversation/coordinator/c1")
    const d = await openDraft("k-create")
    fireEvent.click(d.getByRole("button", { name: "Écarter", hidden: true }))
    await settle()
    expect(writes()).toEqual([])
    expect(context().querySelector('[data-draft-call="k-create"]')?.textContent).toMatch(/écarté/)
  })

  it("does not offer again a draft an earlier build of the page recorded as decided", async () => {
    // The stored name must not change: drafts already saved or dismissed would be offered again.
    localStorage.setItem("assistant.persona-drafts", JSON.stringify({ "c1:k-create": "dismissed" }))
    host()
    await open("conversation/coordinator/c1")
    await waitFor(() => expect(within(context()).getByRole("heading", { name: /En attente de vous/ }).textContent).toBe("En attente de vous1"))
    expect(context().querySelector('[data-draft-call="k-create"]')?.textContent).toMatch(/écarté/)
  })

  it("refuses to offer a draft made on a revision the file has left", async () => {
    host({ results: [{ id: "k-edit", output: editResult() }], revision: () => "sha256:budget-9" })
    await open("conversation/coordinator/c1")
    const d = await openDraft("k-edit")
    expect(d.getByRole("alert", { hidden: true }).textContent).toMatch(/a changé depuis ce brouillon/)
    expect((d.getByRole("button", { name: "Enregistrer", hidden: true }) as HTMLButtonElement).disabled).toBe(true)
    expect(writes()).toEqual([])
  })

  it.each([
    ["a stale revision", { status: 409, body: { code: "definition_changed", errors: [] } }, /^Refusé : le fichier a changé depuis ce brouillon\. Rien n’a été écrit\.$/],
    ["an invalid field", { status: 422, body: { code: "definition_invalid", errors: [{ code: "definition_invalid", path: "/tools/files", message: "write is never granted" }] } }, /^Refusé : write is never granted\. Rien n’a été écrit/],
    ["a duplicate create", { status: 409, body: { code: "definition_exists", errors: [] } }, /^Refusé : un persona « bibliothecaire » existe déjà/],
  ] as const)("says what the save refused on %s, and writes once", async (what, answer, text) => {
    const create = what === "a duplicate create"
    host({ results: [create ? { id: "k-create", output: createResult } : { id: "k-edit", output: editResult() }], put: () => answer })
    await open("conversation/coordinator/c1")
    const d = await openDraft(create ? "k-create" : "k-edit")
    fireEvent.click(d.getByRole("button", { name: create ? "Créer ce persona" : "Enregistrer", hidden: true }))
    await settle()
    expect(d.getByRole("status", { hidden: true }).textContent).toMatch(text)
    expect(writes()).toHaveLength(1)
  })

  it("never sends again a save whose answer was lost", async () => {
    host({ results: [{ id: "k-edit", output: editResult() }], put: () => ({ status: 502 }) })
    await open("conversation/coordinator/c1")
    const d = await openDraft("k-edit")
    fireEvent.click(d.getByRole("button", { name: "Enregistrer", hidden: true }))
    await settle()
    expect(d.getByRole("status", { hidden: true }).textContent).toMatch(/^Résultat inconnu : l’enregistrement a peut-être eu lieu\. Il n’est pas renvoyé/)
    expect(d.queryByRole("button", { name: "Enregistrer", hidden: true })).toBeNull()
    expect(writes()).toHaveLength(1)
  })

  it("reads a clean Personas editor again after a saved draft, and keeps an unsaved one", async () => {
    host({ results: [{ id: "k-edit", output: editResult() }] })
    await open("personas/budget")
    expect(((await screen.findByLabelText("Description courte")) as HTMLInputElement).value).toBe("Help the owner reason about budgets")
    await go("conversation/coordinator/c1")
    const d = await openDraft("k-edit")
    fireEvent.click(d.getByRole("button", { name: "Enregistrer", hidden: true }))
    await settle()
    fireEvent.click(document.querySelector<HTMLElement>('[data-action="draft-close"]')!)
    await go("personas/budget")
    await waitFor(() => expect((screen.getByLabelText("Description courte") as HTMLInputElement).value).toBe("Household budget"))
  })
})

describe("a fifth persona", () => {
  it("is listed in Personas, the conversation picker and task assignment", async () => {
    host()
    await open("personas/bibliothecaire")
    const roster = await screen.findByRole("navigation", { name: "Personas" })
    await waitFor(() => expect(within(roster).getAllByRole("link").map((a) => a.getAttribute("href"))).toContain("#personas/bibliothecaire"))
    expect(within(roster).getByText("Bibliothecaire")).toBeTruthy()
    await go("conversation/bibliothecaire")
    const picker = await screen.findByRole("group", { name: "Persona" })
    await waitFor(() => expect(within(picker).getByRole("button", { name: "Bibliothecaire" }).getAttribute("aria-pressed")).toBe("true"))
    await go("taches")
    fireEvent.click(await screen.findByRole("button", { name: "Ajouter une tâche" }))
    const dialog = await waitFor(() => { const d = document.querySelector<HTMLElement>('[role="dialog"]'); expect(d).toBeTruthy(); return d! })
    await waitFor(() => expect([...within(dialog).getByLabelText("Pour").querySelectorAll("option")].map((o) => o.getAttribute("value"))).toContain("persona:bibliothecaire"))
  })
})
