// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"

/**
 * The Personas screen on the engine host: each persona's definition read from GET .../definition and saved whole with
 * PUT, on the revision it was read at. A fake host keeps one file per persona and answers as the assistant does
 * (crates/assistant/src/persona_editor.rs): 409 definition_changed for a stale revision, 422 definition_invalid naming
 * the field, and the saved view with `applied`.
 */
type Call = { method: string; path: string; headers: Record<string, string>; body: string | null }
let calls: Call[] = []

const tool = (name: string, granted: boolean, available = true, reason?: string) => ({ name, granted, available, ...(reason ? { reason } : {}) })
const engineOnly = (name: string) => tool(name, false, false, `${name} is an engine tool, granted to the Coordinator only`)
function viewOf(persona: string, rev: number, over: Record<string, unknown> = {}) {
  const coordinator = persona === "coordinator"
  return {
    persona,
    file: `/home/o/.config/withnav-assistant/personas/${persona}.md`,
    revision: `sha256:${persona}-${rev}`,
    description: coordinator ? "Your default contact" : "Shopping help",
    role: coordinator ? "## Votre rôle\nVous répondez au propriétaire." : "Aidez à **comparer** les achats.",
    role_note: "The persona's contract…",
    model: { configured: null, assignment: null, default_agent: "mock/mock-model", host_override: null, effective: "mock/mock-model", source: "default_agent", options: `/api/v1/personas/${persona}/models` },
    access: "full",
    root: { configured: null, default: `/home/o/.assistant/${persona}`, running: `/home/o/.assistant/${persona}` },
    tools: [
      { id: "files", whole: false, whole_allowed: true, tools: ["read", "grep", "glob", "write", "edit"].map((n) => tool(n, true)) },
      { id: "agentic", whole: false, whole_allowed: true, tools: [tool("ask", false), tool("skill", coordinator), tool("task", false)] },
      // fetch and bash: grantable by name, held by no persona by default, never by a whole group.
      { id: "web", whole: false, whole_allowed: false, tools: [tool("fetch", false)], note: "fetch reads any http(s) address…" },
      { id: "shell", whole: false, whole_allowed: false, tools: [tool("bash", false)], note: "bash runs any command…" },
      // Memory: memory_remember for any persona, by name, granted to none by default.
      { id: "memory", whole: false, whole_allowed: false, tools: [tool("memory_remember", false)] },
      // The task board may be granted to any persona, by command or whole; none holds it by default but the Coordinator.
      { id: "tasks", whole: coordinator, whole_allowed: true, tools: [tool("tasks_read", coordinator), tool("task_create", coordinator)] },
      // Reminders: grantable to any persona, held by none until the owner ticks them.
      { id: "reminders", whole: false, whole_allowed: true, tools: [tool("timers_read", false), tool("timer_create", false), tool("timer_cancel", false)] },
      // Introspection: the Coordinator's alone, granted to none by default.
      { id: "introspection", whole: false, whole_allowed: coordinator, tools: ["personas_list", "models_list", "mcp_servers"].map((n) => coordinator ? tool(n, false) : tool(n, false, false, `${n} reads the host, granted to the Coordinator only`)) },
      // Delegation: the Coordinator's alone, by name, granted to none by default.
      { id: "delegation", whole: false, whole_allowed: false, tools: [coordinator ? tool("persona_delegate", false) : tool("persona_delegate", false, false, "persona_delegate delegates to a persona, granted to the Coordinator only")] },
      // Missions: the Coordinator's alone, each tool by name, none granted by default.
      { id: "missions", whole: false, whole_allowed: false, tools: ["mission_draft", "missions_read"].map((n) => coordinator ? tool(n, false) : tool(n, false, false, `${n} prepares the owner's missions, granted to the Coordinator only`)) },
      { id: "workflows", whole: false, whole_allowed: coordinator, tools: coordinator ? [tool("workflows_read", true), tool("workflow_propose", false)] : [engineOnly("workflows_read")] },
      { id: "system", whole: false, whole_allowed: false, tools: [tool("todo", false), tool("request_secret", false, false, "request_secret is never granted to a persona")] },
    ],
    // As the host serves them: `offered` in the server's own order, granted or not; null while it cannot be reached.
    mcp: coordinator
      ? { servers: [{ id: "searxng", declared: true, state: null, granted: [], whole: false, offered: ["searxng_news", "searxng_web_search", "web_url_read"] }] }
      : { servers: [
        // Granted by name, one name the server no longer offers.
        { id: "searxng", declared: true, state: "ready", granted: ["searxng_web_search", "old_search"], whole: false, offered: ["searxng_news", "searxng_web_search", "web_url_read"] },
        // Declared, granted whole, offline.
        { id: "docs", declared: true, state: "failed", granted: [], whole: true, offered: null },
        // Granted by name, not declared, unreachable.
        { id: "thunderbird", declared: false, state: null, granted: ["list_mail"], whole: false, offered: null },
      ] },
    // Shopper's memory is on, the Coordinator's off; automatic tasks start off.
    memory: persona === "shopper",
    auto_tasks: false,
    auto_tasks_concurrent: null,
    auto_tasks_per_hour: null,
    auto_tasks_note: "SERVER AUTO-TASKS NOTE IN ENGLISH",
    decision_model: true,
    pending_restart: [],
    ...over,
  }
}

type Reply = { status: number; body?: unknown }
/** The host: one definition per persona, a revision bumped on each save, and optional overrides per request. */
type Fact = { id: string; text: string; created_at: string; source?: string }
function host(opts: { override?: (c: Call) => Reply | undefined; view?: (persona: string, rev: number) => ReturnType<typeof viewOf> } = {}) {
  const revs: Record<string, number> = { coordinator: 1, shopper: 1 }
  // Each persona's own facts, newest first: one persona's never appear under another.
  const facts: Record<string, Fact[]> = {
    shopper: [
      { id: "f2", text: "Le budget vélo est de 260 €.", created_at: "2026-12-10T09:00:00Z" },
      { id: "f1", text: "Préférer les magasins de Lyon.", created_at: "2026-12-01T09:00:00Z", source: "owner" },
    ],
    coordinator: [{ id: "c1", text: "Le résumé du matin part à 7 h 30.", created_at: "2026-12-02T09:00:00Z" }],
  }
  let next = 10
  const saved: Record<string, unknown> = {}
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const headers: Record<string, string> = {}
    new Headers(init?.headers).forEach((v, k) => { headers[k] = v })
    const c: Call = { method: init?.method ?? "GET", path: url.pathname + url.search, headers, body: typeof init?.body === "string" ? init.body : null }
    calls.push(c)
    const json = (status: number, body: unknown) => new Response(body === undefined ? null : JSON.stringify(body), { status, headers: { "content-type": "application/json" } })
    const r = opts.override?.(c)
    if (r) return json(r.status, r.body)
    if (c.path === "/api/v1/session") return json(200, { via: "cookie", expires_at: "2027-01-08T09:00:00Z" })
    if (c.path.startsWith("/api/v1/tasks?") || c.path.startsWith("/api/v1/cards?")) return json(200, { items: [], watermark: 0 })
    if (c.path === "/api/v1/personas") return json(200, { personas: [{ id: "coordinator" }, { id: "shopper" }] })
    if (c.path === "/api/v1/auto-tasks") {
      const shopper = (saved.shopper ?? viewOf("shopper", revs.shopper)) as { auto_tasks?: boolean; auto_tasks_concurrent?: number | null; auto_tasks_per_hour?: number | null }
      return json(200, {
        per_persona: 2, total: 4, per_hour: 6, total_running: 1,
        personas: [
          { persona: "shopper", served: true, on: shopper.auto_tasks === true, paused: false, running: 1, started_this_hour: 2, concurrent: shopper.auto_tasks_concurrent ?? 2, per_hour: shopper.auto_tasks_per_hour ?? 6 },
          { persona: "coordinator", served: false, on: false, paused: true, running: 0, started_this_hour: 0, concurrent: 2, per_hour: 6 },
        ],
      })
    }
    const mem = c.path.match(/^\/api\/v1\/personas\/(\w+)\/memory(?:\/([^/?]+))?(?:\?q=(.*))?$/)
    if (mem) {
      const [, persona, id, q] = mem
      const list = facts[persona]
      if (c.method === "GET") {
        const needle = q ? decodeURIComponent(q).toLowerCase() : ""
        const enabled = ((saved[persona] ?? viewOf(persona, revs[persona])) as { memory: boolean }).memory
        return json(200, { persona, enabled, facts: list.filter((f) => f.text.toLowerCase().includes(needle)) })
      }
      if (c.method === "POST") {
        const fact = { id: `f${next++}`, text: JSON.parse(c.body!).text, created_at: "2026-12-12T09:00:00Z", source: "owner" }
        list.unshift(fact)
        return json(201, fact)
      }
      const at = list.findIndex((f) => f.id === id)
      if (at < 0) return json(404, { code: "not_found" })
      const [gone] = list.splice(at, 1)
      return json(200, { ...gone, removed: true })
    }
    const m = c.path.match(/^\/api\/v1\/personas\/(\w+)\/(definition|models|conversations)$/)
    if (!m) return json(404, { code: "not_found" })
    const [, persona, what] = m
    const make = opts.view ?? viewOf
    if (what === "models") return json(200, { models: [{ name: "mock/mock-model", gateway: "mock", provider_group: "mock" }, { name: "mock/other-model", gateway: "mock", provider_group: "mock" }] })
    if (what === "conversations") return json(200, { sessions: persona === "shopper" ? [{ id: "s1", title: "Lampe", live: false, model: "mock/mock-model" }] : [] })
    if (c.method === "GET") return json(200, saved[persona] ?? make(persona, revs[persona]))
    const edit = JSON.parse(c.body!)
    if (edit.revision !== `sha256:${persona}-${revs[persona]}`) return json(409, { status: 409, code: "definition_changed", title: "x", errors: [{ code: "definition_changed", path: "", message: "the definition changed since it was read; read it again" }] })
    const previous = (saved[persona] ?? make(persona, revs[persona])) as ReturnType<typeof viewOf>
    const grants = (v: ReturnType<typeof viewOf>) => JSON.stringify((v.mcp.servers as { id: string; whole: boolean; granted: string[] }[]).filter((x) => x.whole || x.granted.length).map((x) => [x.id, x.whole, [...x.granted].sort()]))
    revs[persona]++
    const before = make(persona, revs[persona])
    const view = { ...before, description: edit.description, role: edit.role, model: { ...before.model, configured: edit.model }, root: { ...before.root, configured: edit.root },
      tools: before.tools.map((g) => { const e = edit.tools.find((x: { group: string }) => x.group === g.id); return { ...g, whole: e.whole, tools: g.tools.map((t) => ({ ...t, granted: e.whole ? t.available : e.granted.includes(t.name) })) } }),
      mcp: { servers: (before.mcp.servers as { id: string }[]).map((s) => {
        const e = edit.mcp.find((x: { server: string }) => x.server === s.id)
        return { ...s, whole: !!e?.whole, granted: e && !e.whole ? e.tools : [] }
      }) },
      memory: edit.memory ?? previous.memory,
      auto_tasks: edit.auto_tasks ?? previous.auto_tasks,
      auto_tasks_concurrent: "auto_tasks_concurrent" in edit ? edit.auto_tasks_concurrent : previous.auto_tasks_concurrent,
      auto_tasks_per_hour: "auto_tasks_per_hour" in edit ? edit.auto_tasks_per_hour : previous.auto_tasks_per_hour,
      pending_restart: ["mcp", "root"].filter((f) => f === "root" ? edit.root !== null : false) }
    saved[persona] = view
    const mcpChanged = grants(previous) !== grants(view as ReturnType<typeof viewOf>)
    return json(200, { ...view, applied: { next_message: edit.auto_tasks !== undefined ? ["auto_tasks"] : edit.memory !== undefined ? ["memory"] : mcpChanged ? ["role", "mcp"] : ["role"] } })
  }))
  return { revs, facts }
}

const settle = () => act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)) })
async function open(hash: string) {
  location.hash = hash
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
}
const goTo = async (hash: string) => { await act(async () => { location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")) }); await settle() }
const puts = () => calls.filter((c) => c.method === "PUT")
const lastEdit = () => JSON.parse(puts().at(-1)!.body!)
const group = (name: string) => screen.getByRole("group", { name })
const box = (scope: HTMLElement, name: string | RegExp) => within(scope).getByRole("checkbox", { name })

// jsdom has no Web Animations: the tabs and checkboxes wait for their transitions through it.
beforeEach(() => { location.hash = ""; Element.prototype.getAnimations ??= () => [] })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("Personas", () => {
  it("reads each definition and shows it as the file holds it, with nothing written", async () => {
    host()
    await open("personas/shopper")
    const roster = await screen.findByRole("navigation", { name: "Personas" })
    await waitFor(() => expect(within(roster).getAllByText("mock/mock-model")).toHaveLength(2))
    expect(within(roster).queryByText(/Coordinateur dans Conversation/)).toBeNull()
    expect(await screen.findByRole("heading", { level: 1, name: "Shopper" })).toBeTruthy()
    expect(screen.getByText("/home/o/.config/withnav-assistant/personas/shopper.md")).toBeTruthy()
    expect((screen.getByLabelText("Description courte") as HTMLInputElement).value).toBe("Shopping help")
    expect((screen.getByLabelText("Rôle") as HTMLTextAreaElement).value).toBe("Aidez à **comparer** les achats.")
    // A selection of every file tool is a selection, not the whole group.
    expect(within(group("Fichiers")).getByText("Sélection · 5 sur 5")).toBeTruthy()
    expect(box(group("Fichiers"), /Fichiers/).getAttribute("aria-checked")).toBe("mixed")
    // fetch and bash are offered by name, none ticked; web search is MCP's.
    expect(box(group("Web"), "fetch").getAttribute("aria-checked")).toBe("false")
    expect(box(group("Shell"), "bash").getAttribute("aria-checked")).toBe("false")
    expect(within(group("Web")).getByText(/recherche web est un outil de serveur MCP/)).toBeTruthy()
    expect(screen.queryByText(/aucun persona ne le reçoit/)).toBeNull()
    // The engine's groups belong to the Coordinator.
    // The task board is Shopper's to be granted, nothing granted yet; the workflow tools stay the Coordinator's.
    expect(within(group("Tâches")).getByText("Aucun")).toBeTruthy()
    expect(box(group("Tâches"), "tasks_read").getAttribute("aria-checked")).toBe("false")
    expect(within(group("Tâches")).getByText(/ne lui est offert que dans vos conversations, et seulement avec l’accès Complet/)).toBeTruthy()
    expect(within(group("Workflows")).getByText("Réservé au Coordinateur")).toBeTruthy()
    expect(box(group("Système"), "request_secret").hasAttribute("disabled") || box(group("Système"), "request_secret").getAttribute("aria-disabled") === "true").toBe(true)
    // Every tool a server offers, granted or not, then a granted name it no longer offers; one box per server.
    const searx = within(screen.getByRole("list", { name: "Serveur MCP searxng" }))
    expect(searx.getAllByRole("listitem").map((li) => li.textContent)).toEqual(["searxng_news", "searxng_web_search", "web_url_read", "old_searchplus proposé"])
    expect(searx.getAllByRole("checkbox").map((b) => b.getAttribute("aria-checked"))).toEqual(["false", "true", "false", "true"])
    const server = document.querySelector('[data-mcp-server="searxng"][role="checkbox"]')!
    expect(server.getAttribute("aria-checked")).toBe("mixed")
    expect(server.getAttribute("aria-label")).toBe("Serveur searxng")
    expect(within(group("searxng")).getByText("Sélection · 1 sur 3")).toBeTruthy()
    // Whole and offline: kept as whole, the list unknown.
    expect(box(group("docs"), "Serveur docs").getAttribute("aria-checked")).toBe("true")
    expect(within(group("docs")).getByText("injoignable")).toBeTruthy()
    expect(within(group("docs")).getByText(/y compris ceux qu’il ajoutera/)).toBeTruthy()
    expect(screen.getByText(/Absent de persona-mcp.json/)).toBeTruthy()
    expect(screen.getByText(/un outil retiré est refusé dès sa prochaine utilisation/)).toBeTruthy()
    expect(screen.getByRole("switch", { name: "Mémoire activée" }).getAttribute("aria-checked")).toBe("true")
    // Telegram is only named among what uses the id or a pause: this screen sets nothing of it.
    expect(screen.queryByRole("heading", { name: /Telegram/ })).toBeNull()
    expect(screen.queryByRole("region", { name: "Modifications non enregistrées" })).toBeNull()
    expect(calls.filter((c) => c.method !== "GET")).toEqual([])
    const get = calls.find((c) => c.path === "/api/v1/personas/shopper/definition")!
    expect("authorization" in get.headers).toBe(false)
  })

  it("shows automatic tasks with the French text and status, and saves the switch in the definition", async () => {
    host()
    await open("personas/shopper")
    const sw = await screen.findByRole("switch", { name: "Tâches automatiques activées" })
    expect(sw.getAttribute("aria-checked")).toBe("false")
    expect(screen.getByText("Activé : ce persona travaille seul sur les tâches ordinaires qui lui sont confiées par vous ou par le Coordinateur. Chaque tâche lance un tour de modèle sans vous, qui peut être facturé. Une tâche créée par un workflow ne démarre seule que si son workflow approuvé l’a demandé ; sinon elle se lance à la main.")).toBeTruthy()
    expect(screen.queryByText(/SERVER AUTO-TASKS NOTE/)).toBeNull()
    const status = () => document.querySelector<HTMLElement>('[data-section="auto-tasks-status"]')
    await waitFor(() => expect(status()?.textContent).toBe("En cours : 1 sur 2 · lancées cette heure : 2 sur 6"))
    const reads = () => calls.filter((c) => c.method === "GET" && c.path === "/api/v1/auto-tasks").length
    const before = reads()
    fireEvent.click(sw)
    expect(within(screen.getByRole("region", { name: "Modifications non enregistrées" })).getByText("· Tâches automatiques")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(lastEdit().auto_tasks).toBe(true)
    await waitFor(() => expect(reads()).toBeGreaterThan(before))
    expect(status()?.textContent).toBe("En cours : 1 sur 2 · lancées cette heure : 2 sur 6")
    await goTo("personas/coordinator")
    await waitFor(() => expect(status()?.textContent).toBe("En cours : 0 sur 2 · lancées cette heure : 0 sur 6 · en pause · non servi par cette instance"))
  })

  it("edits per-persona automatic task limits, clears them to inherit, and shows their resolved status", async () => {
    host()
    await open("personas/shopper")
    const concurrent = await screen.findByLabelText("Tâches simultanées") as HTMLInputElement
    const hourly = screen.getByLabelText("Tâches par heure") as HTMLInputElement
    expect(concurrent.value).toBe("")
    expect(hourly.value).toBe("")
    const status = () => document.querySelector<HTMLElement>('[data-section="auto-tasks-status"]')
    await waitFor(() => expect(status()?.textContent).toBe("En cours : 1 sur 2 · lancées cette heure : 2 sur 6"))
    expect(concurrent.placeholder).toContain("2")
    expect(hourly.placeholder).toContain("6")
    fireEvent.change(concurrent, { target: { value: "4" } })
    fireEvent.change(hourly, { target: { value: "3" } })
    const bar = screen.getByRole("region", { name: "Modifications non enregistrées" })
    expect(bar.textContent).toMatch(/tâches simultanées.*tâches par heure/i)
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(lastEdit().auto_tasks_concurrent).toBe(4)
    expect(lastEdit().auto_tasks_per_hour).toBe(3)
    await waitFor(() => expect(status()?.textContent).toBe("En cours : 1 sur 4 · lancées cette heure : 2 sur 3"))
    fireEvent.change(concurrent, { target: { value: "" } })
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    const cleared = lastEdit()
    expect(cleared.auto_tasks_concurrent).toBeNull()
    expect("auto_tasks_per_hour" in cleared).toBe(false)
    await waitFor(() => expect(status()?.textContent).toBe("En cours : 1 sur 2 · lancées cette heure : 2 sur 3"))
  })

  it("marks the automatic-tasks section when a limit is refused by the server", async () => {
    host({ override: (c) => (c.method === "PUT" ? { status: 422, body: { status: 422, code: "definition_invalid", title: "x", errors: [{ code: "definition_invalid", path: "/auto_tasks_per_hour", message: "auto_tasks_per_hour must be an integer from 1 to 100" }] } } : undefined) })
    await open("personas/shopper")
    const hourly = await screen.findByLabelText("Tâches par heure")
    fireEvent.change(hourly, { target: { value: "3" } })
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(screen.getAllByRole("alert").map((el) => el.textContent).join(" ")).toMatch(/Modification refusée\/auto_tasks_per_hour : auto_tasks_per_hour must be an integer from 1 to 100/)
    expect(screen.getByRole("heading", { name: "Tâches automatiques" }).closest("section")!.dataset.invalid).toBe("true")
  })

  it.each([
    ["Tâches simultanées", "auto_tasks_concurrent"],
    ["Tâches par heure", "auto_tasks_per_hour"],
  ] as const)("keeps a malformed %s input out of an unrelated save and lets it be corrected or cleared", async (label, field) => {
    host({
      view: (persona, rev) => viewOf(persona, rev, {
        auto_tasks_concurrent: field === "auto_tasks_concurrent" ? 1 : null,
        auto_tasks_per_hour: field === "auto_tasks_per_hour" ? 1 : null,
      }),
    })
    await open("personas/shopper")
    const input = await screen.findByLabelText(label) as HTMLInputElement
    expect(input.value).toBe("1")
    Object.defineProperty(input, "validity", { configurable: true, value: { badInput: true, valid: false } })
    fireEvent.change(input, { target: { value: "" } })
    expect(input.getAttribute("aria-invalid")).toBe("true")
    expect(screen.getAllByRole("alert").some((el) => /entier de 1 à 100/.test(el.textContent ?? ""))).toBe(true)
    fireEvent.change(screen.getByLabelText("Description courte"), { target: { value: "Aide aux achats" } })
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(puts()).toHaveLength(0)
    // Correcting the malformed input to a valid integer saves it.
    Object.defineProperty(input, "validity", { configurable: true, value: { badInput: false, valid: true } })
    fireEvent.change(input, { target: { value: "2" } })
    expect(input.getAttribute("aria-invalid")).toBeNull()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(puts()).toHaveLength(1)
    expect(lastEdit()[field]).toBe(2)
    // A genuine blank inherits the shared default.
    fireEvent.change(input, { target: { value: "" } })
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(puts()).toHaveLength(2)
    expect(lastEdit()[field]).toBeNull()
  })

  it.each([
    ["Tâches simultanées", "auto_tasks_concurrent"],
    ["Tâches par heure", "auto_tasks_per_hour"],
  ] as const)("refuses %s values outside whole 1 to 100 without writing", async (label, field) => {
    host()
    await open("personas/shopper")
    const input = await screen.findByLabelText(label) as HTMLInputElement
    for (const bad of ["0", "101", "1.5", "-1"]) {
      fireEvent.change(input, { target: { value: bad } })
      expect(input.getAttribute("aria-invalid")).toBe("true")
      expect(screen.getAllByRole("alert").some((el) => /entier de 1 à 100/.test(el.textContent ?? ""))).toBe(true)
      fireEvent.change(screen.getByLabelText("Description courte"), { target: { value: `Aide ${bad}` } })
      fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
      await settle()
      expect(puts()).toHaveLength(0)
    }
    fireEvent.change(input, { target: { value: "1" } })
    expect(input.getAttribute("aria-invalid")).toBeNull()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(puts()).toHaveLength(1)
    expect(lastEdit()[field]).toBe(1)
  })

  it("edits the role with a preview, keeps the draft across personas, and saves it whole on its revision", async () => {
    host()
    await open("personas/shopper")
    const role = await screen.findByLabelText("Rôle")
    fireEvent.change(role, { target: { value: "## Achats\n- Comparez **trois** offres" } })
    const bar = screen.getByRole("region", { name: "Modifications non enregistrées" })
    expect(within(bar).getByText("· Rôle")).toBeTruthy()
    fireEvent.click(screen.getByRole("tab", { name: "Aperçu" }))
    expect((await screen.findByText("trois")).tagName).toBe("STRONG")
    // Another persona and back: the edit is still there, and the roster marks it.
    await goTo("personas/coordinator")
    expect(await screen.findByRole("heading", { level: 1, name: "Coordinateur" })).toBeTruthy()
    expect(within(screen.getByRole("navigation", { name: "Personas" })).getByText(", modifications non enregistrées")).toBeTruthy()
    await goTo("personas/shopper")
    fireEvent.click(await screen.findByRole("tab", { name: "Écrire" }))
    expect((screen.getByLabelText("Rôle") as HTMLTextAreaElement).value).toBe("## Achats\n- Comparez **trois** offres")
    fireEvent.click(within(screen.getByRole("region", { name: "Modifications non enregistrées" })).getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(puts()).toHaveLength(1)
    expect(puts()[0].path).toBe("/api/v1/personas/shopper/definition")
    expect(puts()[0].headers["x-assistant-request"]).toBe("1")
    expect(lastEdit()).toEqual({
      revision: "sha256:shopper-1", description: "Shopping help", role: "## Achats\n- Comparez **trois** offres", model: null, access: "full", root: null,
      tools: [
        { group: "files", whole: false, granted: ["read", "grep", "glob", "write", "edit"] },
        { group: "agentic", whole: false, granted: [] },
        { group: "web", whole: false, granted: [] },
        { group: "shell", whole: false, granted: [] },
        { group: "memory", whole: false, granted: [] },
        { group: "tasks", whole: false, granted: [] },
        { group: "reminders", whole: false, granted: [] },
        { group: "introspection", whole: false, granted: [] },
        { group: "delegation", whole: false, granted: [] },
        { group: "missions", whole: false, granted: [] },
        { group: "workflows", whole: false, granted: [] },
        { group: "system", whole: false, granted: [] },
      ],
      // An unrelated edit sends every grant back as read: exact names (one no longer offered), a whole offline server.
      mcp: [{ server: "searxng", whole: false, tools: ["searxng_web_search", "old_search"] }, { server: "docs", whole: true, tools: [] }, { server: "thunderbird", whole: false, tools: ["list_mail"] }],
    })
    expect(await screen.findByText(/Enregistré à .* dans shopper\.md\. En vigueur dès le prochain message, dans les conversations en cours aussi : rôle/)).toBeTruthy()
    expect(screen.queryByRole("region", { name: "Modifications non enregistrées" })).toBeNull()
    // Read again later, the file holds the saved role.
    cleanup()
    await open("personas/shopper")
    expect(((await screen.findByLabelText("Rôle")) as HTMLTextAreaElement).value).toBe("## Achats\n- Comparez **trois** offres")
  })

  it("turns a whole group into a selection when one tool is unticked, and never widens a selection by itself", async () => {
    host()
    await open("personas/coordinator")
    const tasks = await screen.findByRole("group", { name: "Tâches" })
    expect(within(tasks).getByText("Groupe entier")).toBeTruthy()
    fireEvent.click(box(tasks, "task_create"))
    expect(within(tasks).getByText("Sélection · 1 sur 2")).toBeTruthy()
    // A selection of files stays a selection: ticking the group box is the owner's explicit choice to grant it whole.
    const files = group("Fichiers")
    fireEvent.click(box(files, "edit"))
    expect(within(files).getByText("Sélection · 4 sur 5")).toBeTruthy()
    fireEvent.click(box(files, /Fichiers/))
    expect(within(files).getByText("Groupe entier")).toBeTruthy()
    const bar = screen.getByRole("region", { name: "Modifications non enregistrées" })
    expect(within(bar).getByText("· Droits")).toBeTruthy()
    fireEvent.click(within(bar).getByRole("button", { name: "Enregistrer" }))
    await settle()
    const edit = lastEdit()
    expect(edit.tools.find((g: { group: string }) => g.group === "tasks")).toEqual({ group: "tasks", whole: false, granted: ["tasks_read"] })
    expect(edit.tools.find((g: { group: string }) => g.group === "files")).toEqual({ group: "files", whole: true, granted: [] })
    expect(edit.tools.find((g: { group: string }) => g.group === "workflows")).toEqual({ group: "workflows", whole: false, granted: ["workflows_read"] })
    // A declared server nobody granted is not sent: no grant comes from reading it.
    expect(edit.mcp).toEqual([])
  })

  it("grants a server whole only when the owner ticks its box or its last missing tool, and narrows whole to exact names", async () => {
    host()
    await open("personas/shopper")
    const searx = () => group("searxng")
    const serverBox = () => document.querySelector<HTMLElement>('[data-mcp-server="searxng"][role="checkbox"]')!
    await screen.findByRole("group", { name: "searxng" })
    // Ticking tools one by one: a selection until the last missing one of the complete offer.
    fireEvent.click(box(searx(), "searxng_news"))
    expect(serverBox().getAttribute("aria-checked")).toBe("mixed")
    expect(within(searx()).getByText("Sélection · 2 sur 3")).toBeTruthy()
    fireEvent.click(box(searx(), "web_url_read"))
    expect(serverBox().getAttribute("aria-checked")).toBe("true")
    expect(within(searx()).getByText("Serveur entier")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(lastEdit().mcp[0]).toEqual({ server: "searxng", whole: true, tools: [] })
    expect(screen.getByText(/En vigueur dès le prochain message, dans les conversations en cours aussi : .*outils MCP\./)).toBeTruthy()
    // Unticking one tool of the whole server leaves the exact names of the others.
    fireEvent.click(box(searx(), "searxng_news"))
    expect(within(searx()).getByText("Sélection · 2 sur 3")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(lastEdit().mcp[0]).toEqual({ server: "searxng", whole: false, tools: ["searxng_web_search", "web_url_read"] })
    expect(screen.getByText(/dans les conversations en cours aussi : .*outils MCP\./)).toBeTruthy()
    // The server's box: from a selection to nothing, then to the whole server.
    fireEvent.click(serverBox())
    expect(serverBox().getAttribute("aria-checked")).toBe("false")
    fireEvent.click(serverBox())
    expect(serverBox().getAttribute("aria-checked")).toBe("true")
    fireEvent.click(serverBox())
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    // Nothing granted: the server is left out of the edit.
    expect(lastEdit().mcp.map((s: { server: string }) => s.server)).toEqual(["docs", "thunderbird"])
  })

  it("keeps an unreachable server's grants and lets nothing new be ticked there", async () => {
    host()
    await open("personas/shopper")
    const thunder = await screen.findByRole("group", { name: "thunderbird" })
    expect(within(thunder).getByText("non déclaré")).toBeTruthy()
    // An undeclared server cannot go whole: its box only withdraws and gives back its names.
    fireEvent.click(box(thunder, "Serveur thunderbird"))
    expect(box(thunder, "Serveur thunderbird").getAttribute("aria-checked")).toBe("false")
    fireEvent.click(box(thunder, "Serveur thunderbird"))
    expect(box(thunder, "Serveur thunderbird").getAttribute("aria-checked")).toBe("mixed")
    expect(screen.queryByRole("region", { name: "Modifications non enregistrées" })).toBeNull()
    // A whole offline server: withdrawn, then given back whole.
    const docs = group("docs")
    fireEvent.click(box(docs, "Serveur docs"))
    expect(within(docs).getByText("Aucun")).toBeTruthy()
    fireEvent.click(box(docs, "Serveur docs"))
    expect(box(docs, "Serveur docs").getAttribute("aria-checked")).toBe("true")
    expect(screen.queryByRole("region", { name: "Modifications non enregistrées" })).toBeNull()
    // Withdrawing an offline grant is sent as such; nothing else moves.
    fireEvent.click(box(thunder, "list_mail"))
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(lastEdit().mcp).toEqual([{ server: "searxng", whole: false, tools: ["searxng_web_search", "old_search"] }, { server: "docs", whole: true, tools: [] }])
  })

  it("grants Shopper the task board by command, or whole when both commands are ticked, without widening by itself", async () => {
    host()
    await open("personas/shopper")
    const tasks = () => group("Tâches")
    await screen.findByRole("group", { name: "Tâches" })
    fireEvent.click(box(tasks(), "tasks_read"))
    expect(within(tasks()).getByText("Sélection · 1 sur 2")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(lastEdit().tools.find((g: { group: string }) => g.group === "tasks")).toEqual({ group: "tasks", whole: false, granted: ["tasks_read"] })
    // Ticking the last missing command grants the group whole.
    fireEvent.click(box(tasks(), "task_create"))
    expect(within(tasks()).getByText("Groupe entier")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(lastEdit().tools.find((g: { group: string }) => g.group === "tasks")).toEqual({ group: "tasks", whole: true, granted: [] })
  })

  it("lets the owner grant Rappels command by command, nothing granted by reading it", async () => {
    host()
    await open("personas/shopper")
    const reminders = await screen.findByRole("group", { name: "Rappels" })
    expect(within(reminders).getByText("Lire, poser et arrêter des rappels pour vous")).toBeTruthy()
    expect(within(reminders).getByText(/il ne réveille pas Shopper et ne lance rien/)).toBeTruthy()
    expect(within(reminders).getAllByRole("checkbox").map((b) => b.getAttribute("aria-checked"))).toEqual(["false", "false", "false", "false"])
    expect(screen.queryByRole("region", { name: "Modifications non enregistrées" })).toBeNull()
    fireEvent.click(box(reminders, "timers_read"))
    fireEvent.click(box(reminders, "timer_create"))
    expect(within(reminders).getByText("Sélection · 2 sur 3")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(lastEdit().tools.find((g: { group: string }) => g.group === "reminders")).toEqual({ group: "reminders", whole: false, granted: ["timers_read", "timer_create"] })
  })

  it("lets the Coordinator be granted Introspection, saving nothing itself, and keeps it from every other persona", async () => {
    host()
    await open("personas/coordinator")
    const intro = await screen.findByRole("group", { name: "Introspection" })
    expect(within(intro).getByText("Lire qui peut faire quoi, avec quel modèle, et rédiger des brouillons de persona")).toBeTruthy()
    expect(within(intro).getByText(/^N’enregistre rien : .*ce que le service peut vraiment appeler.*rédige un brouillon .*que vous seul enregistrez/)).toBeTruthy()
    expect(within(intro).queryByText(/lecture seule/i)).toBeNull()
    fireEvent.click(box(intro, "models_list"))
    expect(within(intro).getByText("Sélection · 1 sur 3")).toBeTruthy()
    fireEvent.click(box(intro, /Introspection/))
    expect(within(intro).getByText("Groupe entier")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(lastEdit().tools.find((g: { group: string }) => g.group === "introspection")).toEqual({ group: "introspection", whole: true, granted: [] })
    cleanup()
    await open("personas/shopper")
    const other = await screen.findByRole("group", { name: "Introspection" })
    expect(within(other).getByText("Réservé au Coordinateur")).toBeTruthy()
    expect(within(other).getByText(/ne s’accordent qu’à lui/)).toBeTruthy()
    for (const b of within(other).getAllByRole("checkbox")) expect(b.hasAttribute("disabled") || b.getAttribute("aria-disabled") === "true" || b.hasAttribute("data-disabled")).toBe(true)
    expect(within(other).getAllByText(/lit la configuration de Bosco, réservé au Coordinateur/)).toHaveLength(3)
  })

  it("grants bash and fetch one by one, ticking nothing else, and says what they do", async () => {
    host()
    await open("personas/shopper")
    const shell = await screen.findByRole("group", { name: "Shell" })
    expect(within(shell).getByText(/avec votre compte utilisateur\. Il démarre dans le dossier du persona sans y être enfermé/)).toBeTruthy()
    expect(within(shell).getByText(/ne propose alors que « Une fois » ou « Refuser », jamais « Toujours »/)).toBeTruthy()
    fireEvent.click(box(shell, "bash"))
    expect(within(shell).getByText("Par outil · 1 sur 1")).toBeTruthy()
    // The python skill needs skill, which is not ticked for the owner.
    expect(shell.querySelector('[data-status="no-skill"]')?.textContent).toMatch(/la compétence python ne sera pas chargée/)
    expect(box(group("Agentique"), "skill").getAttribute("aria-checked")).toBe("false")
    fireEvent.click(box(group("Web"), "fetch"))
    expect(within(group("Web")).getByText(/réseau local compris/)).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    const tools = lastEdit().tools
    expect(tools.find((g: { group: string }) => g.group === "shell")).toEqual({ group: "shell", whole: false, granted: ["bash"] })
    expect(tools.find((g: { group: string }) => g.group === "web")).toEqual({ group: "web", whole: false, granted: ["fetch"] })
    // Nothing else moved: the other grants go back as read.
    expect(tools.find((g: { group: string }) => g.group === "agentic")).toEqual({ group: "agentic", whole: false, granted: [] })
    expect(tools.find((g: { group: string }) => g.group === "files")).toEqual({ group: "files", whole: false, granted: ["read", "grep", "glob", "write", "edit"] })
    expect(lastEdit().mcp).toEqual([{ server: "searxng", whole: false, tools: ["searxng_web_search", "old_search"] }, { server: "docs", whole: true, tools: [] }, { server: "thunderbird", whole: false, tools: ["list_mail"] }])
  })

  it("says where Shell is ticked that it runs without the owner, and links to a missing Décision model", async () => {
    host()
    await open("personas/shopper")
    const shell = await screen.findByRole("group", { name: "Shell" })
    expect(within(shell).getByText(/Il tourne aussi sans vous, dans les travaux confiés et les tâches/)).toBeTruthy()
    expect(shell.textContent).not.toMatch(/Seulement dans vos conversations/)
    fireEvent.click(box(shell, "bash"))
    expect(shell.querySelector('[data-status="no-judge"]')).toBeNull()
  })

  it("says a granted bash is inactive under read-only access, and loads python with skill", async () => {
    host()
    await open("personas/coordinator")
    const shell = await screen.findByRole("group", { name: "Shell" })
    fireEvent.click(box(shell, "bash"))
    // The Coordinator has skill: nothing to warn about.
    expect(shell.querySelector('[data-status]')).toBeNull()
    fireEvent.change(screen.getByLabelText("Accès"), { target: { value: "read-only" } })
    expect(shell.querySelector('[data-status="inactive"]')?.textContent).toBe("Inactif : en lecture seule, bash est retiré au persona.")
    expect(screen.getByText(/Lecture seule retire au persona les outils de Bosco qui écrivent \(fichiers, tâches…\) et bash/)).toBeTruthy()
  })

  it("grants the Coordinator persona_delegate by name only, apart from the task tool, and keeps it from the others", async () => {
    host()
    await open("personas/coordinator")
    const deleg = await screen.findByRole("group", { name: "Délégation" })
    expect(within(deleg).getByText("Confier un but au tour d’un autre persona")).toBeTruthy()
    expect(deleg.querySelector('[data-section="delegation-group-note"]')?.textContent).toMatch(/nouvelle conversation à lui.*sans vous.*jugé par vos règles puis par le modèle « Décision ».*Ce n’est pas l’outil task \(un sous-agent\), ni une simple attribution de tâche, qui ne démarre rien\./)
    expect(box(deleg, "persona_delegate").getAttribute("aria-checked")).toBe("false")
    fireEvent.click(box(deleg, "persona_delegate"))
    expect(within(deleg).getByText("Par outil · 1 sur 1")).toBeTruthy()
    expect(box(group("Agentique"), "task").getAttribute("aria-checked")).toBe("false")
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    const tools = lastEdit().tools
    expect(tools.find((g: { group: string }) => g.group === "delegation")).toEqual({ group: "delegation", whole: false, granted: ["persona_delegate"] })
    expect(tools.find((g: { group: string }) => g.group === "agentic")).toEqual({ group: "agentic", whole: false, granted: ["skill"] })
    cleanup()
    await open("personas/shopper")
    const other = await screen.findByRole("group", { name: "Délégation" })
    expect(within(other).getByText("Réservé au Coordinateur")).toBeTruthy()
    expect(within(other).getAllByText(/délègue à un persona, réservé au Coordinateur/).length).toBeGreaterThan(0)
  })

  it("grants the Coordinator mission_draft and missions_read one by one, never as a whole group, and keeps them from the others", async () => {
    host()
    await open("personas/coordinator")
    const missions = await screen.findByRole("group", { name: "Missions" })
    expect(within(missions).getByText("Préparer vos missions programmées et les lire, sans rien programmer")).toBeTruthy()
    expect(missions.querySelector('[data-section="missions-group-note"]')?.textContent).toMatch(/Chaque outil s’accorde à part\..*un brouillon ne programme jamais rien par lui-même, seul votre clic sur « Programmer la mission » le fait\..*sans pouvoir les arrêter ni les changer\./)
    fireEvent.click(box(missions, "mission_draft"))
    expect(within(missions).getByText("Par outil · 1 sur 2")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(lastEdit().tools.find((g: { group: string }) => g.group === "missions")).toEqual({ group: "missions", whole: false, granted: ["mission_draft"] })
    fireEvent.click(box(missions, "missions_read"))
    expect(within(missions).getByText("Par outil · 2 sur 2")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(lastEdit().tools.find((g: { group: string }) => g.group === "missions")).toEqual({ group: "missions", whole: false, granted: ["mission_draft", "missions_read"] })
    cleanup()
    await open("personas/shopper")
    const other = await screen.findByRole("group", { name: "Missions" })
    expect(within(other).getByText("Réservé au Coordinateur")).toBeTruthy()
    expect(within(other).getAllByText(/prépare vos missions, réservé au Coordinateur/).length).toBeGreaterThan(0)
  })

  it("promotes a native group to whole when its last missing tool is ticked, where the persona may hold it whole", async () => {
    host()
    await open("personas/coordinator")
    const workflows = await screen.findByRole("group", { name: "Workflows" })
    expect(within(workflows).getByText("Sélection · 1 sur 2")).toBeTruthy()
    fireEvent.click(box(workflows, "workflow_propose"))
    expect(within(workflows).getByText("Groupe entier")).toBeTruthy()
    // Not where the group cannot be whole: the system group stays by name.
    fireEvent.click(box(group("Système"), "todo"))
    expect(within(group("Système")).getByText("Par outil · 1 sur 1")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    const tools = lastEdit().tools
    expect(tools.find((g: { group: string }) => g.group === "workflows")).toEqual({ group: "workflows", whole: true, granted: [] })
    expect(tools.find((g: { group: string }) => g.group === "system")).toEqual({ group: "system", whole: false, granted: ["todo"] })
  })

  it("keeps the draft and writes nothing when the file changed since it was read, then reads it again on request", async () => {
    const { revs } = host()
    await open("personas/shopper")
    fireEvent.change(await screen.findByLabelText("Description courte"), { target: { value: "Aide aux achats" } })
    revs.shopper = 2
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(screen.getByRole("alert").textContent).toMatch(/Le fichier a changé depuis sa lecture.*vos modifications sont toujours là/)
    expect((screen.getByLabelText("Description courte") as HTMLInputElement).value).toBe("Aide aux achats")
    fireEvent.click(screen.getByRole("button", { name: /Relire le fichier/ }))
    await settle()
    expect((screen.getByLabelText("Description courte") as HTMLInputElement).value).toBe("Shopping help")
    expect(screen.queryByRole("region", { name: "Modifications non enregistrées" })).toBeNull()
    fireEvent.change(screen.getByLabelText("Description courte"), { target: { value: "Aide aux achats" } })
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(lastEdit().revision).toBe("sha256:shopper-2")
    expect(screen.getByText(/Enregistré à/)).toBeTruthy()
  })

  it("names the refused field, marks its section and keeps the draft", async () => {
    host({ override: (c) => (c.method === "PUT" ? { status: 422, body: { status: 422, code: "definition_invalid", title: "x", errors: [{ code: "definition_invalid", path: "/model", message: "unknown model mock/other-model" }] } } : undefined) })
    await open("personas/shopper")
    fireEvent.change(await screen.findByLabelText("Modèle de ce persona"), { target: { value: "mock/other-model" } })
    expect(within(screen.getByRole("region", { name: "Modifications non enregistrées" })).getByText("· Modèle")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(screen.getByRole("alert").textContent).toMatch(/Modification refusée\/model : unknown model mock\/other-model\. Rien n’a été écrit\./)
    expect(screen.getByRole("heading", { name: "Modèle" }).closest("section")!.dataset.invalid).toBe("true")
    expect((screen.getByLabelText("Modèle de ce persona") as HTMLSelectElement).value).toBe("mock/other-model")
    fireEvent.click(screen.getByRole("button", { name: "Abandonner" }))
    expect((screen.getByLabelText("Modèle de ce persona") as HTMLSelectElement).value).toBe("")
    expect(screen.queryByRole("region", { name: "Modifications non enregistrées" })).toBeNull()
  })

  it("says when config.json's assignment wins, and when the file was edited outside the page", async () => {
    host({ view: (persona, rev) => viewOf(persona, rev, {
      model: { configured: "mock/other-model", assignment: "mock/mock-model", default_agent: "mock/mock-model", host_override: null, effective: "mock/mock-model", source: "assignment", options: "" },
      root: { configured: "/home/o/notes", default: `/home/o/.assistant/${persona}`, running: `/home/o/.assistant/${persona}` },
      pending_restart: ["root"],
    }) })
    await open("personas/shopper")
    expect(await screen.findByText(/Imposé par la configuration globale/)).toBeTruthy()
    expect(screen.getByText("agents.shopper.model")).toBeTruthy()
    expect(screen.getByText(/Le fichier a été modifié hors de cette page/).parentElement!.textContent).toMatch(/dossier de travail/)
    expect(screen.getByText(/^En service :/).textContent).toBe("En service : /home/o/.assistant/shopper.")
    fireEvent.click(screen.getByRole("button", { name: "Revenir au défaut" }))
    expect((screen.getByLabelText("Chemin") as HTMLInputElement).value).toBe("")
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(lastEdit().root).toBeNull()
    expect(lastEdit().model).toBe("mock/other-model")
  })

  it("says a definition it cannot read is unreadable, and offers to read it again", async () => {
    host({ override: (c) => (c.path === "/api/v1/personas/shopper/definition" ? { status: 409, body: { status: 409, code: "definition_unreadable", title: "x", errors: [{ code: "definition_unreadable", path: "/file", message: "unknown key colour" }] } } : undefined) })
    await open("personas/shopper")
    expect(await screen.findByText("Définition de Shopper illisible")).toBeTruthy()
    expect(screen.getByText(/unknown key colour.*garde la définition qu’il applique/)).toBeTruthy()
    expect(screen.getByRole("button", { name: "Relire" })).toBeTruthy()
    expect(screen.queryByLabelText("Rôle")).toBeNull()
  })
})

describe("Personas opened at a persona's rights", () => {
  const rights = () => document.getElementById("pz-h-rights")
  const original = Element.prototype.scrollIntoView
  afterEach(() => { Element.prototype.scrollIntoView = original })

  it("scrolls to and focuses « Droits (outils) » once the definition is read, on a cold load of #personas/<id>/outils", async () => {
    const scrolled: Element[] = []
    Element.prototype.scrollIntoView = function (this: Element) { scrolled.push(this) }
    host()
    await open("personas/shopper/outils")
    await waitFor(() => expect(document.activeElement).toBe(rights()))
    expect(rights()!.textContent).toBe("Droits (outils)")
    // Only the heading scrolls the page; the roster never pulls it back.
    expect(scrolled).toEqual([rights()])
    expect(within(screen.getByRole("navigation", { name: "Personas" })).getByRole("link", { name: /Shopper/ }).getAttribute("aria-current")).toBe("page")
    // Later edits never pull the focus back.
    fireEvent.change(screen.getByLabelText("Description courte"), { target: { value: "Autre" } })
    ;(document.querySelector<HTMLElement>("#pz-model") ?? document.body).focus()
    await settle()
    expect(document.activeElement).not.toBe(rights())
    // Re-renders (an edit, the dirty mark in the roster) scroll nothing.
    expect(scrolled).toEqual([rights()])
    expect(calls.filter((c) => c.method !== "GET")).toEqual([])
  })

  it("brings the persona shown into the one-row roster sideways only, once, never scrolling the page", async () => {
    const scrolled: Element[] = []
    const sideways: { el: Element; left: number }[] = []
    Element.prototype.scrollIntoView = function (this: Element) { scrolled.push(this) }
    const rect = Element.prototype.getBoundingClientRect
    const scrollTo = Element.prototype.scrollTo
    // A phone: the roster is 360 px wide and Shopper's card sits past its right edge.
    Element.prototype.getBoundingClientRect = function (this: Element) {
      const at = (l: number, r: number) => ({ left: l, right: r, top: 0, bottom: 60, width: r - l, height: 60, x: l, y: 0, toJSON() {} }) as DOMRect
      if (this.tagName === "NAV") return at(0, 360)
      if (this.getAttribute("aria-current") === "page") return at(430, 638)
      return at(0, 0)
    }
    Element.prototype.scrollTo = function (this: Element, o?: ScrollToOptions | number) { sideways.push({ el: this, left: typeof o === "object" ? o.left ?? 0 : 0 }) } as typeof Element.prototype.scrollTo
    try {
      host()
      await open("personas/shopper/outils")
      await waitFor(() => expect(document.activeElement).toBe(rights()))
      expect(sideways).toEqual([{ el: screen.getByRole("navigation", { name: "Personas" }), left: 278 }])
      fireEvent.change(screen.getByLabelText("Description courte"), { target: { value: "Autre" } })
      await settle()
      expect(sideways).toHaveLength(1)
      expect(scrolled).toEqual([rights()])
    } finally {
      Element.prototype.getBoundingClientRect = rect
      Element.prototype.scrollTo = scrollTo
    }
  })

  it("moves nothing on a plain visit, and brings the rights of the persona the link names", async () => {
    Element.prototype.scrollIntoView = () => {}
    host()
    await open("personas/shopper")
    await waitFor(() => expect(rights()).toBeTruthy())
    expect(document.activeElement).not.toBe(rights())
    await act(async () => { location.hash = "personas/coordinator/outils"; window.dispatchEvent(new HashChangeEvent("hashchange")) })
    await settle()
    await waitFor(() => expect(document.activeElement).toBe(rights()))
    expect(within(screen.getByRole("navigation", { name: "Personas" })).getByRole("link", { name: /Coordinateur/ }).getAttribute("aria-current")).toBe("page")
  })
})

describe("Personas workflow tools", () => {
  const offered = [
    { name: "mcp__Workflow__classeur", kind: "pinned", workflow: "classeur", description: "Classe un document et renvoie sa décision." },
    { name: "workflow_search", kind: "search", description: "Lists the other workflows this persona may call, by id and description." },
    { name: "workflow_call", kind: "call", description: "Calls one workflow found with workflow_search and returns its outputs." },
  ]
  const hostWith = (tools: unknown[], status = 200) => host({
    override: (c) => c.path === "/api/v1/personas/shopper/workflow-tools" ? { status, body: status === 200 ? { persona: "shopper", tools } : { code: "owner_only" } } : undefined,
  })

  it("lists what the model receives: the pinned workflow with its id, then the search and the call, marked as such", async () => {
    hostWith(offered)
    await open("personas/shopper")
    const list = await screen.findByRole("list", { name: "Outils de workflows de Shopper" })
    const items = within(list).getAllByRole("listitem")
    expect(items.map((li) => li.getAttribute("data-tool"))).toEqual(["mcp__Workflow__classeur", "workflow_search", "workflow_call"])
    expect(items[0].getAttribute("data-kind")).toBe("pinned")
    expect(within(items[0]).getByText("workflow : classeur")).toBeTruthy()
    expect(within(items[0]).getByText("Classe un document et renvoie sa décision.")).toBeTruthy()
    expect(items[1].getAttribute("data-kind")).toBe("search")
    expect(within(items[1]).getByText("recherche de workflows")).toBeTruthy()
    expect(items[2].getAttribute("data-kind")).toBe("call")
    expect(within(items[2]).getByText("appel de workflow")).toBeTruthy()
    expect(calls.filter((c) => c.path === "/api/v1/personas/shopper/workflow-tools").map((c) => c.method)).toEqual(["GET"])
    expect(calls.filter((c) => c.method !== "GET")).toEqual([])
  })

  it("says a persona with no callable workflow gets neither the search nor the call", async () => {
    hostWith([])
    await open("personas/shopper")
    expect(await screen.findByText("Aucun workflow appelable : ce persona ne reçoit aucun outil de workflow.")).toBeTruthy()
    expect(screen.queryByRole("list", { name: "Outils de workflows de Shopper" })).toBeNull()
    expect(screen.queryByText(/workflow_search|workflow_call|mcp__Workflow__/)).toBeNull()
  })

  it("says the list cannot be read when the host refuses it, and keeps the rest of the rights", async () => {
    hostWith([], 403)
    await open("personas/shopper")
    expect(await screen.findByText(/Outils de workflows illisibles/)).toBeTruthy()
    expect(screen.queryByRole("list", { name: "Outils de workflows de Shopper" })).toBeNull()
    expect(screen.getByRole("heading", { name: "Droits (outils)" })).toBeTruthy()
  })
})

describe("Personas memory", () => {
  const memory = () => document.querySelector<HTMLElement>('[data-section="memory"]')!
  const listed = () => [...memory().querySelectorAll("[data-fact-id]")].map((li) => li.getAttribute("data-fact-id"))
  const writes = () => calls.filter((c) => c.method !== "GET")
  const bar = () => screen.queryByRole("region", { name: "Modifications non enregistrées" })

  it("lists each persona's own facts, switching persona writes nothing", async () => {
    host()
    await open("personas/shopper")
    await waitFor(() => expect(listed()).toEqual(["f2", "f1"]))
    expect(within(memory()).getByText("2 faits")).toBeTruthy()
    expect(within(memory()).getByText(/les faits que vous écrivez ici et, si vous lui accordez memory_remember/)).toBeTruthy()
    expect(within(memory()).getByText(/ces faits et ceux que tous les personas partagent, 50 au plus et dans la limite de 8 000 caractères ; une conversation déjà en cours garde ce qu’elle avait/)).toBeTruthy()
    await act(async () => { location.hash = "personas/coordinator"; window.dispatchEvent(new HashChangeEvent("hashchange")) })
    await settle()
    await waitFor(() => expect(listed()).toEqual(["c1"]))
    expect(screen.queryByText("Le budget vélo est de 260 €.")).toBeNull()
    // Off: the facts stay listed and editable, and nothing reads them.
    expect(screen.getByRole("switch", { name: "Mémoire activée" }).getAttribute("aria-checked")).toBe("false")
    expect(within(memory()).getByText(/Désactivée, les faits restent ici, modifiables, et aucune conversation de Coordinateur ne les lit/)).toBeTruthy()
    expect(writes()).toEqual([])
    expect(bar()).toBeNull()
  })

  it("reads the facts again on returning to a persona, showing one the persona noted meanwhile, its staged changes kept", async () => {
    const { facts } = host()
    await open("personas/shopper")
    await waitFor(() => expect(listed()).toEqual(["f2", "f1"]))
    expect(within(memory()).getByText(/^Ajouté par vous le /)).toBeTruthy()
    expect(within(memory()).getByText(/^Ajouté le /)).toBeTruthy()
    expect(within(memory()).getByText(/ceux qu’il note quand vous le lui demandez dans une conversation\. S’y ajoute ce que Bosco a compris de vos conversations et ne vaut que pour Shopper\./)).toBeTruthy()
    fireEvent.change(within(memory()).getByLabelText("Nouveau fait"), { target: { value: "Gardé en attente." } })
    fireEvent.click(within(memory()).getByRole("button", { name: "Ajouter" }))
    const reads = () => calls.filter((c) => c.method === "GET" && c.path === "/api/v1/personas/shopper/memory").length
    const before = reads()
    // Shopper's conversation writes a fact while Personas is not shown.
    await act(async () => { location.hash = "aujourdhui"; window.dispatchEvent(new HashChangeEvent("hashchange")) })
    await settle()
    facts.shopper.unshift({ id: "f9", text: "Le vélo doit être livré le samedi.", created_at: "2026-12-12T10:00:00Z", source: "persona" })
    await act(async () => { location.hash = "personas/shopper"; window.dispatchEvent(new HashChangeEvent("hashchange")) })
    await settle()
    await waitFor(() => expect(listed()).toEqual(["f9", "f2", "f1"]))
    const row = memory().querySelector<HTMLElement>('[data-fact-id="f9"]')!
    expect(within(row).getByText(/^Noté par Shopper à votre demande, avec ses mots, le /)).toBeTruthy()
    expect(within(row).queryByText(/par vous/)).toBeNull()
    expect(within(memory()).getByText("Gardé en attente.")).toBeTruthy()
    // One read per return, no polling.
    await settle()
    expect(reads() - before).toBe(1)
    expect(calls.filter((c) => c.method !== "GET")).toEqual([])
  })

  it("names the memory group and says memory_remember also needs the switch", async () => {
    host()
    await open("personas/shopper")
    const group = await screen.findByRole("group", { name: "Mémoire" })
    expect(within(group).getByText("Noter un fait que vous lui demandez de retenir")).toBeTruthy()
    expect(group.querySelector('[data-section="memory-group-note"]')?.textContent).toMatch(/Il faut aussi activer sa mémoire \(section Mémoire\) : sans elle, rien n’est noté\..*Seules les conversations nouvelles ou reprises le lisent\./)
  })

  it("stages additions and removals with Restore, keeps them across personas, and discards without writing", async () => {
    host()
    await open("personas/shopper")
    await waitFor(() => expect(listed()).toEqual(["f2", "f1"]))
    fireEvent.change(within(memory()).getByLabelText("Nouveau fait"), { target: { value: "Jamais d’achat sans accord." } })
    fireEvent.click(within(memory()).getByRole("button", { name: "Ajouter" }))
    fireEvent.click(within(memory()).getByRole("button", { name: "Supprimer : Préférer les magasins de Lyon." }))
    expect(within(memory()).getByText("Ajouté à l’enregistrement")).toBeTruthy()
    expect(within(memory()).getByText("Supprimé à l’enregistrement")).toBeTruthy()
    expect(within(bar()!).getByText("· Mémoire")).toBeTruthy()
    await act(async () => { location.hash = "personas/coordinator"; window.dispatchEvent(new HashChangeEvent("hashchange")) })
    await settle()
    expect(within(screen.getByRole("navigation", { name: "Personas" })).getByText(", modifications non enregistrées")).toBeTruthy()
    await act(async () => { location.hash = "personas/shopper"; window.dispatchEvent(new HashChangeEvent("hashchange")) })
    await settle()
    fireEvent.click(within(memory()).getByRole("button", { name: "Rétablir : Préférer les magasins de Lyon." }))
    expect(within(memory()).queryByText("Supprimé à l’enregistrement")).toBeNull()
    expect(within(memory()).getByText("Ajouté à l’enregistrement")).toBeTruthy()
    fireEvent.click(within(bar()!).getByRole("button", { name: "Abandonner" }))
    expect(within(memory()).queryByText("Jamais d’achat sans accord.")).toBeNull()
    expect(bar()).toBeNull()
    expect(writes()).toEqual([])
  })

  it("saves the switch alone in the definition and each fact change once", async () => {
    const { facts } = host()
    await open("personas/shopper")
    await waitFor(() => expect(listed()).toEqual(["f2", "f1"]))
    fireEvent.click(screen.getByRole("switch", { name: "Mémoire activée" }))
    fireEvent.change(within(memory()).getByLabelText("Nouveau fait"), { target: { value: "Livraison au bureau." } })
    fireEvent.click(within(memory()).getByRole("button", { name: "Ajouter" }))
    fireEvent.click(within(memory()).getByRole("button", { name: "Supprimer : Le budget vélo est de 260 €." }))
    fireEvent.click(within(bar()!).getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(writes().map((c) => [c.method, c.path, c.headers["x-assistant-request"]])).toEqual([
      ["PUT", "/api/v1/personas/shopper/definition", "1"],
      ["POST", "/api/v1/personas/shopper/memory", "1"],
      ["DELETE", "/api/v1/personas/shopper/memory/f2", "1"],
    ])
    const edit = JSON.parse(writes()[0].body!)
    // Only the switch moved: every grant and field goes back as read.
    expect(edit.memory).toBe(false)
    expect(edit.mcp).toEqual([{ server: "searxng", whole: false, tools: ["searxng_web_search", "old_search"] }, { server: "docs", whole: true, tools: [] }, { server: "thunderbird", whole: false, tools: ["list_mail"] }])
    expect(edit.tools.find((g: { group: string }) => g.group === "files")).toEqual({ group: "files", whole: false, granted: ["read", "grep", "glob", "write", "edit"] })
    expect(JSON.parse(writes()[1].body!)).toEqual({ text: "Livraison au bureau." })
    expect(writes()[2].body).toBeNull()
    expect(facts.shopper.map((f) => f.text)).toEqual(["Livraison au bureau.", "Préférer les magasins de Lyon."])
    expect(within(memory()).getByText("Mémoire : 1 fait ajouté, 1 supprimé.")).toBeTruthy()
    expect(screen.getByText(/En vigueur dès le prochain message, dans les conversations en cours aussi : mémoire/)).toBeTruthy()
    expect(bar()).toBeNull()
  })

  it("keeps a refused change to save again, without repeating what succeeded", async () => {
    let refuse = true
    host({ override: (c) => (refuse && c.method === "POST" && c.body?.includes("Trop") ? { status: 503, body: { status: 503, code: "memory_unavailable", title: "x" } } : undefined) })
    await open("personas/shopper")
    await waitFor(() => expect(listed()).toEqual(["f2", "f1"]))
    for (const text of ["Bon fait.", "Trop tôt."]) {
      fireEvent.change(within(memory()).getByLabelText("Nouveau fait"), { target: { value: text } })
      fireEvent.click(within(memory()).getByRole("button", { name: "Ajouter" }))
    }
    fireEvent.click(within(bar()!).getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(writes().map((c) => c.body)).toEqual([JSON.stringify({ text: "Bon fait." }), JSON.stringify({ text: "Trop tôt." })])
    expect(within(memory()).getByText(/^Non ajouté :/)).toBeTruthy()
    expect(within(memory()).getByText(/Mémoire : 1 changement non enregistré ; il reste à enregistrer\. Fait : 1 fait ajouté\./)).toBeTruthy()
    expect(within(bar()!).getByText("· Mémoire")).toBeTruthy()
    refuse = false
    fireEvent.click(within(bar()!).getByRole("button", { name: "Enregistrer" }))
    await settle()
    expect(writes().slice(2).map((c) => [c.method, c.body])).toEqual([["POST", JSON.stringify({ text: "Trop tôt." })]])
    expect(bar()).toBeNull()
  })

  it("searches the memory inline", async () => {
    host()
    await open("personas/shopper")
    await waitFor(() => expect(listed()).toEqual(["f2", "f1"]))
    fireEvent.change(within(memory()).getByRole("searchbox", { name: "Rechercher dans la mémoire" }), { target: { value: "VÉLO" } })
    await waitFor(() => expect(listed()).toEqual(["f2"]), { timeout: 2000 })
    expect(calls.some((c) => c.path === "/api/v1/personas/shopper/memory?q=V%C3%89LO")).toBe(true)
    expect(writes()).toEqual([])
  })
})

describe("what an update brings", () => {
  it("« Choisir » ticks the new rights, saves nothing, and declines what he leaves once he saves", async () => {
    let answered: unknown
    host({ override: (c) => {
      if (c.path === "/api/v1/persona-updates") return { status: 200, body: { updates: answered ? [] : [{ persona: "shopper", revision: "sha256:shopper-1", maybe_removed: false, role: null, rights: [{ tool: "memory_remember", words: "retenir un fait" }, { tool: "fetch", words: "lire une page" }] }] } }
      if (c.path === "/api/v1/personas/shopper/update") { answered = JSON.parse(c.body!); return { status: 200, body: { updates: [] } } }
    } })
    await open("personas/shopper")
    await act(async () => { fireEvent.click(await screen.findByText("Choisir")) })
    await settle()
    expect(box(group("Web"), "fetch").getAttribute("aria-checked")).toBe("true")
    expect(puts()).toHaveLength(0)
    await act(async () => { fireEvent.click(box(group("Web"), "fetch")) })
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: /^Enregistrer/ })) })
    await settle()
    expect(puts()).toHaveLength(1)
    expect(answered).toEqual({ revision: "sha256:shopper-2", take: false, tools: ["fetch"] })
  })
})

describe("declining after « Choisir »", () => {
  const offer = { persona: "shopper", revision: "sha256:shopper-1", maybe_removed: false, role: null, rights: [{ tool: "memory_remember", words: "retenir un fait" }, { tool: "fetch", words: "lire une page" }] }
  const serve = () => {
    let declined = false
    host({ override: (c) => {
      if (c.path === "/api/v1/persona-updates") return { status: 200, body: { updates: declined ? [] : [offer] } }
      if (c.path === "/api/v1/personas/shopper/update") { declined = true; return { status: 200, body: { updates: [] } } }
    } })
  }
  const press = async (element: HTMLElement) => { await act(async () => { fireEvent.click(element) }); await settle() }

  it("unticks what the offer ticked and nothing he ticked himself", async () => {
    serve()
    await open("personas/shopper")
    await press(box(group("Shell"), "bash"))
    await press(await screen.findByText("Choisir"))
    await press(screen.getByText("Non merci"))
    expect(box(group("Web"), "fetch").getAttribute("aria-checked")).toBe("false")
    expect(box(group("Shell"), "bash").getAttribute("aria-checked")).toBe("true")
  })

  it("unticks them too when he pressed « Choisir » twice", async () => {
    serve()
    await open("personas/shopper")
    await press(await screen.findByText("Choisir"))
    await press(screen.getByText("Choisir"))
    await press(screen.getByText("Non merci"))
    expect(box(group("Web"), "fetch").getAttribute("aria-checked")).toBe("false")
  })

  it("does not save rights declined in another page since", async () => {
    let elsewhere = false
    host({ override: (c) => (c.path === "/api/v1/persona-updates" ? { status: 200, body: { updates: elsewhere ? [] : [offer] } } : undefined) })
    await open("personas/shopper")
    await press(await screen.findByText("Choisir"))
    await press(box(group("Shell"), "bash"))
    elsewhere = true
    await press(screen.getByRole("button", { name: /^Enregistrer/ }))
    expect(puts()).toHaveLength(0)
    expect(document.body.textContent).toContain("refusés dans une autre page")
    expect(box(group("Web"), "fetch").getAttribute("aria-checked")).toBe("false")
    expect(box(group("Shell"), "bash").getAttribute("aria-checked")).toBe("true")
    await press(screen.getByRole("button", { name: /^Enregistrer/ }))
    expect(puts()).toHaveLength(1)
    expect(puts()[0].body).not.toContain("fetch\"")
  })

  it("ticks once: what he unticked stays so when he comes back", async () => {
    serve()
    await open("personas/shopper")
    await press(await screen.findByText("Choisir"))
    await press(box(group("Web"), "fetch"))
    await goTo("personas/coordinator")
    await goTo("personas/shopper")
    expect(box(group("Web"), "fetch").getAttribute("aria-checked")).toBe("false")
  })
})

describe("the outside agents of the Coordinator", () => {
  it("says where he ticks that « N’utiliser que ce modèle » keeps everything here", async () => {
    host({ view: (p, rev) => viewOf(p, rev, { only_model: true, agents: ["helper"], declared_agents: [{ id: "helper", name: "Helper", enabled: true }] }) })
    await open("personas/coordinator")
    const card = await screen.findByRole("group", { name: "Agents extérieurs" })
    expect(card.textContent).toContain("« N’utiliser que ce modèle » est coché : rien ne sera confié")
  })

  const view = (persona: string, rev: number) => viewOf(persona, rev, persona === "coordinator" ? { agents: [], declared_agents: [{ id: "helper", name: "Helper", enabled: true }, { id: "old", name: "Ancien", enabled: false }] } : {})

  it("ticks one in the sheet and saves it with the definition; another persona has none", async () => {
    host({ view })
    await open("personas/coordinator")
    const card = await screen.findByRole("group", { name: "Agents extérieurs" })
    expect(card.textContent).toContain("désactivé")
    fireEvent.click(box(card, "Agent Helper"))
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer/ }))
    await waitFor(() => expect(puts()).toHaveLength(1))
    expect(lastEdit().agents).toEqual(["helper"])
    await goTo("personas/shopper")
    await screen.findByRole("group", { name: "MCP" })
    expect(screen.queryByRole("group", { name: "Agents extérieurs" })).toBeNull()
  })
})
