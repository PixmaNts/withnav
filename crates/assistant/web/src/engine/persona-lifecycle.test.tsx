// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"

/**
 * Whole personas on the Personas screen: create, name, pause, delete and restore, against a fake host that answers as
 * crates/assistant/src/web/persona_lifecycle.rs does.
 */
type Call = { method: string; path: string; body: unknown }
type Reply = { status: number; body?: unknown }
let calls: Call[] = []

const GROUPS = [
  { id: "files", whole_allowed: true, tools: ["read", "write"], coordinator: false },
  { id: "tasks", whole_allowed: true, tools: ["tasks_read"], coordinator: false },
  { id: "workflows", whole_allowed: true, tools: ["workflows_read"], coordinator: true },
]
function viewOf(persona: string, over: Record<string, unknown> = {}) {
  const coordinator = persona === "coordinator"
  return {
    persona, name: null, file: `/home/o/${persona}.md`, revision: `sha256:${persona}`, description: `Description de ${persona}`, role: `Rôle de ${persona}`, role_note: "",
    model: { configured: "mock/a", assignment: null, default_agent: "mock/a", host_override: null, effective: "mock/a", source: "definition", options: "" },
    access: "read-only", root: { configured: null, default: `/home/o/.assistant/${persona}`, running: `/home/o/.assistant/${persona}` },
    tools: GROUPS.map((g) => {
      const allowed = coordinator || !g.coordinator
      return { id: g.id, whole: coordinator && g.coordinator, whole_allowed: allowed && g.whole_allowed, tools: g.tools.map((name) => ({ name, granted: allowed && name !== "write", available: allowed, ...(allowed ? {} : { reason: `${name} is an engine tool, granted to the Coordinator only` }) })) }
    }),
    mcp: { servers: [{ id: "searxng", declared: true, state: "ready", granted: persona === "shopper" ? ["search"] : [], whole: false, offered: ["search"] }] },
    memory: false, auto_tasks: false, auto_tasks_concurrent: null, auto_tasks_per_hour: null, pending_restart: [], ...over,
  }
}
const deletionOf = (persona: string, over: Record<string, unknown> = {}) => ({
  persona, builtin: persona === "shopper", conversations: 3,
  folder: { path: `/home/o/.assistant/${persona}`, files: 12, bytes: 2_560_000, links: 1 },
  kept: [{ path: "/home/o/projet", code: "elsewhere", detail: "you chose this folder" }], open_tasks: 2, blockers: [], ...over,
})

type Listed = { id: string; name?: string; paused?: boolean }
function host(opts: { personas?: Listed[]; changes?: unknown[]; override?: (c: Call) => Reply | undefined } = {}) {
  const state = { personas: opts.personas ?? [{ id: "coordinator" }, { id: "shopper" }], changes: opts.changes ?? [] as unknown[], names: {} as Record<string, string | null> }
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const c: Call = { method: init?.method ?? "GET", path: url.pathname, body: typeof init?.body === "string" ? JSON.parse(init.body) : null }
    calls.push(c)
    const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": status >= 400 ? "application/problem+json" : "application/json" } })
    const r = opts.override?.(c)
    if (r) return json(r.status, r.body)
    if (c.path === "/api/v1/session") return json(200, { via: "cookie", expires_at: "2027-01-08T09:00:00Z" })
    if (c.path === "/api/v1/proposals") return json(200, { proposals: [] })
    if (c.path === "/api/v1/tasks" || c.path === "/api/v1/cards") return json(200, { items: [], watermark: 0 })
    if (c.path === "/api/v1/agent-asks") return json(200, { asks: [], decided: [] })
    if (c.path === "/api/v1/personas") return json(200, { personas: state.personas })
    if (c.path === "/api/v1/persona-changes") return json(200, { changes: state.changes })
    const m = c.path.match(/^\/api\/v1\/personas\/([\w-]+)\/(\w+)$/)
    if (!m) return json(404, { code: "not_found" })
    const [, persona, what] = m
    const listed = state.personas.find((p) => p.id === persona)
    if (what === "models") return json(200, { models: [{ name: "mock/a" }, { name: "mock/b" }] })
    if (what === "conversations") return json(200, { sessions: [] })
    if (what === "pause" || what === "resume") {
      listed!.paused = what === "pause"
      return json(200, { persona, paused: what === "pause", released_runs: what === "resume" ? 2 : 0 })
    }
    if (what === "restore") {
      state.changes = (state.changes as { persona: string }[]).filter((x) => x.persona !== persona) as typeof state.changes
      return json(200, { persona })
    }
    if (what === "deletion" && c.method === "DELETE") {
      state.changes = []
      return json(200, { persona })
    }
    if (what === "deletion") {
      if (c.method === "GET") return json(200, deletionOf(persona))
      state.personas = state.personas.filter((p) => p.id !== persona)
      state.changes = [{ persona, builtin: false, state: "failed" }]
      return json(202, { persona, state: "failed", tasks: 2, grants: 0 })
    }
    if (what === "definition") {
      const name = state.names[persona] ?? listed?.name ?? null
      if (c.method === "GET") return listed ? json(200, viewOf(persona, { name })) : json(404, { code: "not_found" })
      const edit = c.body as { revision: string; name?: string | null }
      if (edit.revision === "new") {
        state.personas = [...state.personas, { id: persona }]
        return json(201, { persona, file: "f", revision: "r", created: true })
      }
      if (edit.name !== undefined) { state.names[persona] = edit.name; listed!.name = edit.name ?? undefined }
      return json(200, { ...viewOf(persona, { name: state.names[persona] }), applied: { now: ["name"], next_message: [] } })
    }
    return json(404, { code: "not_found" })
  }))
  return state
}

const settle = () => act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)) })
async function open(hash: string) {
  location.hash = hash
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
}
const click = async (el: HTMLElement) => { await act(async () => { fireEvent.click(el) }); await settle() }
const type = (label: string | RegExp, value: string, scope: { getByLabelText: typeof screen.getByLabelText } = screen) => fireEvent.change(scope.getByLabelText(label), { target: { value } })
const sent = (method: string, path: RegExp) => calls.filter((c) => c.method === method && path.test(c.path))

beforeEach(() => { location.hash = ""; Element.prototype.getAnimations ??= () => [] })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("Un cinquième persona", () => {
  it("is listed in Personas, the conversation picker and task assignment", async () => {
    host({ personas: ["coordinator", "budget", "ops", "shopper", "bibliothecaire"].map((id) => ({ id })) })
    await open("personas/bibliothecaire")
    const roster = await screen.findByRole("navigation", { name: "Personas" })
    await waitFor(() => expect(within(roster).getAllByRole("link").map((a) => a.getAttribute("href"))).toContain("#personas/bibliothecaire"))
    expect(within(roster).getByText("Bibliothecaire")).toBeTruthy()
    const go = async (hash: string) => { await act(async () => { location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")) }); await settle() }
    await go("conversation/bibliothecaire")
    const picker = await screen.findByRole("group", { name: "Persona" })
    await waitFor(() => expect(within(picker).getByRole("button", { name: "Bibliothecaire" }).getAttribute("aria-pressed")).toBe("true"))
    await go("taches")
    fireEvent.click(await screen.findByRole("button", { name: "Ajouter une tâche" }))
    const dialog = await waitFor(() => { const d = document.querySelector<HTMLElement>('[role="dialog"]'); expect(d).toBeTruthy(); return d! })
    await waitFor(() => expect([...within(dialog).getByLabelText("Pour").querySelectorAll("option")].map((o) => o.getAttribute("value"))).toContain("persona:bibliothecaire"))
  })
})

describe("Créer un persona", () => {
  it("creates one from the blank template with every group listed and nothing granted, then says it is created", async () => {
    host()
    await open("#personas/shopper")
    await click(screen.getByRole("link", { name: /Créer un persona/ }))
    const form = screen.getByRole("form", { name: "Créer un persona" })
    const create = within(form).getByRole("button", { name: "Créer ce persona" })
    expect(create).toHaveProperty("disabled", true)
    // Why the button is off is written, not only in a tooltip.
    expect(within(form).getByText(/Il manque : l’identifiant, le rôle/)).toBeTruthy()
    type("Identifiant", "Mon Jardin", within(form))
    expect(within(form).getByText(/minuscules sans accent, chiffres/)).toBeTruthy()
    type("Identifiant", "jardin", within(form))
    type("Nom affiché", "Jardinier", within(form))
    type("Description courte", "Le potager", within(form))
    type("Rôle", "Vous tenez le potager.", within(form))
    type("Modèle", "mock/b", within(form))
    type("Dossier de travail", "/home/o/potager", within(form))
    type("Accès", "read-only", within(form))
    await click(create)
    expect(sent("PUT", /personas\/jardin\/definition$/).map((c) => c.body)).toEqual([{
      revision: "new", name: "Jardinier", description: "Le potager", role: "Vous tenez le potager.", model: "mock/b", access: "read-only", root: "/home/o/potager",
      tools: GROUPS.map((g) => ({ group: g.id, whole: false, granted: [] })), mcp: [],
    }])
    expect(within(form).getByRole("status").textContent).toBe("« jardin » est créé.")
    expect(screen.queryByRole("region", { name: "Changements en attente" })).toBeNull()
  })

  it("copies another persona's role and rights, never its name, folder or a right only the Coordinator may hold", async () => {
    host()
    await open("#personas/+nouveau")
    const form = screen.getByRole("form", { name: "Créer un persona" })
    type("Partir de", "coordinator", within(form))
    await settle()
    expect((within(form).getByLabelText("Rôle") as HTMLTextAreaElement).value).toBe("Rôle de coordinator")
    type("Identifiant", "second", within(form))
    await click(within(form).getByRole("button", { name: "Créer ce persona" }))
    const body = sent("PUT", /second\/definition$/)[0].body as { tools: { group: string; whole: boolean; granted: string[] }[]; root: unknown; access: string; name?: unknown }
    expect(body.tools).toEqual([
      { group: "files", whole: false, granted: ["read"] }, { group: "tasks", whole: false, granted: ["tasks_read"] }, { group: "workflows", whole: false, granted: [] },
    ])
    expect([body.root, body.access, body.name]).toEqual([null, "read-only", undefined])
  })

  it("shows the server's refusal beside its field and keeps what was typed", async () => {
    host({ override: (c) => c.method === "PUT" ? { status: 409, body: { status: 409, title: "Conflict", code: "definition_exists", errors: [{ code: "definition_exists", path: "/persona", message: "a persona with this id already exists" }] } } : undefined })
    await open("#personas/+nouveau")
    const form = screen.getByRole("form", { name: "Créer un persona" })
    type("Identifiant", "ops", within(form))
    type("Rôle", "Un rôle.", within(form))
    await click(within(form).getByRole("button", { name: "Créer ce persona" }))
    expect(within(form).getByText(/identifiant est déjà pris/)).toBeTruthy()
    expect(within(form).getByLabelText("Identifiant").getAttribute("aria-invalid")).toBe("true")
    expect((within(form).getByLabelText("Rôle") as HTMLTextAreaElement).value).toBe("Un rôle.")
  })
})

describe("Renommer un persona", () => {
  it("saves the displayed name, shows it, and says in one sentence that the id stays", async () => {
    host()
    await open("#personas/shopper")
    expect(screen.getByText(/ne change jamais : ses conversations, ses tâches/)).toBeTruthy()
    type("Nom affiché", "Courses")
    await click(screen.getByRole("button", { name: "Enregistrer" }))
    expect((sent("PUT", /shopper\/definition$/)[0].body as { name: string }).name).toBe("Courses")
    expect(screen.getByRole("heading", { level: 1, name: "Courses" })).toBeTruthy()
    expect(within(screen.getByRole("navigation", { name: "Personas" })).getByText("Courses")).toBeTruthy()
    expect(screen.getByText(/Enregistré à/).textContent).toMatch(/nom affiché/)
  })
  it("leaves the name out of a save that does not change it", async () => {
    host({ personas: [{ id: "coordinator" }, { id: "shopper", name: "Courses" }] })
    await open("#personas/shopper")
    type("Description courte", "Autre")
    await click(screen.getByRole("button", { name: "Enregistrer" }))
    expect("name" in (sent("PUT", /shopper\/definition$/)[0].body as object)).toBe(false)
  })
})

describe("Mettre en pause", () => {
  it("pauses, says what a pause does, marks the persona, then resumes and says what it released", async () => {
    host()
    await open("#personas/shopper")
    const section = screen.getByRole("region", { name: "Pause" })
    expect(section.textContent).toMatch(/aucune tâche, mission ni étape de workflow ne démarre/)
    expect(section.textContent).toMatch(/réponse en cours va jusqu’au bout/)
    expect(section.textContent).toMatch(/vos nouveaux messages lui sont refusés/)
    expect(section.textContent).toMatch(/exécution de workflow déjà en file ou commencée attend.*continue à la reprise/)
    expect(section.textContent).not.toMatch(/échec/)
    await click(within(section).getByRole("button", { name: "Mettre en pause" }))
    expect(sent("POST", /shopper\/pause$/)).toHaveLength(1)
    expect(within(screen.getByRole("navigation", { name: "Personas" })).getByText("En pause")).toBeTruthy()
    await click(within(section).getByRole("button", { name: "Reprendre" }))
    expect(sent("POST", /shopper\/resume$/)).toHaveLength(1)
    expect(within(section).getByRole("status").textContent).toMatch(/2 exécutions/)
    expect(within(screen.getByRole("navigation", { name: "Personas" })).queryByText("En pause")).toBeNull()
  })
  it("says when the pause could not be changed", async () => {
    host({ override: (c) => /pause$/.test(c.path) ? { status: 500, body: { code: "internal" } } : undefined })
    await open("#personas/shopper")
    const section = screen.getByRole("region", { name: "Pause" })
    await click(within(section).getByRole("button", { name: "Mettre en pause" }))
    expect(within(section).getByRole("alert").textContent).toMatch(/n’a pas changé/)
  })
})

describe("Supprimer un persona", () => {
  const unfold = async () => {
    const section = screen.getByRole("region", { name: "Supprimer ce persona" })
    const details = section.querySelector("details")!
    await act(async () => { details.open = true; fireEvent(details, new Event("toggle")) })
    await settle()
    return section
  }
  it("reads what is erased, asks for the typed id, then deletes and says what failed to be erased", async () => {
    host()
    await open("#personas/shopper")
    expect(sent("GET", /deletion$/)).toHaveLength(0)
    const section = await unfold()
    expect(section.textContent).toMatch(/3 conversations/)
    expect(section.textContent).toMatch(/\/home\/o\/\.assistant\/shopper/)
    expect(section.textContent).toMatch(/12 fichiers, 2,6 Mo/)
    expect(section.textContent).toContain("Le persona disparaît aussitôt, et ses données sont effacées.")
    expect(section.textContent).toMatch(/modèle que l’administration lui attribue/)
    expect(section.textContent).toMatch(/\/home\/o\/projet.*laissé en place/)
    expect(section.textContent).toMatch(/2 tâches ouvertes.*vous reviennent/)
    expect(section.textContent).toMatch(/sauvegardes déjà faites/)
    const button = within(section).getByRole("button", { name: "Supprimer définitivement" })
    expect(button).toHaveProperty("disabled", true)
    type(/Tapez shopper pour confirmer/, "Shopper", within(section))
    expect(button).toHaveProperty("disabled", true)
    type(/Tapez shopper pour confirmer/, "shopper", within(section))
    await click(button)
    expect(sent("POST", /deletion$/).map((c) => c.body)).toEqual([{ confirm: "shopper", folder: "/home/o/.assistant/shopper" }])
    await waitFor(() => expect(within(screen.getByRole("navigation", { name: "Personas" })).queryByText("Shopper")).toBeNull())
    expect(screen.getByRole("region", { name: "Changements en attente" }).textContent).toMatch(/shopper.*supprimé, mais sa suppression n’est pas terminée/)
  })
  it("names what prevents it and what to do first, with no field to confirm", async () => {
    host({ override: (c) => c.method === "GET" && /deletion$/.test(c.path) ? { status: 200, body: deletionOf("shopper", { folder: null, kept: [], blockers: [
      { code: "workflow", message: "x", items: [{ id: "factures", title: "factures" }] }, { code: "mission", message: "x", items: [{ id: "m1", title: "Relire" }] },
      { code: "telegram_topic", message: "x", items: [{ id: "12", title: "topic 12" }] }, { code: "turn_running", message: "x", items: [] },
    ] }) } : undefined })
    await open("#personas/shopper")
    const section = await unfold()
    expect(section.textContent).toMatch(/Suppression impossible pour l’instant/)
    expect(within(section).getByRole("link", { name: "factures" }).getAttribute("href")).toBe("#workflows/factures")
    expect(section.textContent).toMatch(/Relire/)
    expect(section.textContent).toMatch(/12/)
    expect(section.textContent).toMatch(/conversation travaille/)
    expect(within(section).queryByLabelText(/pour confirmer/)).toBeNull()
  })
  it("reads again and explains when something came to depend on it since", async () => {
    let read = 0
    host({ override: (c) => {
      if (!/deletion$/.test(c.path)) return undefined
      if (c.method === "POST") return { status: 409, body: { code: "persona_in_use", errors: [] } }
      return ++read > 1 ? { status: 200, body: deletionOf("shopper", { blockers: [{ code: "task_running", message: "x", items: [{ id: "t1", title: "Comparer" }] }] }) } : undefined
    } })
    await open("#personas/shopper")
    const section = await unfold()
    type(/pour confirmer/, "shopper", within(section))
    await click(within(section).getByRole("button", { name: "Supprimer définitivement" }))
    expect(section.textContent).toMatch(/Rien n’a été supprimé/)
    expect(section.textContent).toMatch(/Comparer/)
  })
  it("says the Coordinator cannot be deleted instead of offering it", async () => {
    host()
    await open("#personas/coordinator")
    const section = screen.getByRole("region", { name: "Supprimer ce persona" })
    expect(section.textContent).toMatch(/Coordinateur ne peut pas être supprimé/)
    expect(section.querySelector("details")).toBeNull()
  })
})

describe("Restaurer un persona fourni", () => {
  it("offers each built-in persona that was never added, without calling it deleted or restored", async () => {
    host({ personas: [{ id: "coordinator" }], changes: ["budget", "ops", "shopper"].map((persona) => ({ persona, builtin: true, state: "available" })) })
    await open("personas")
    const offered = await screen.findByRole("group", { name: "Ajouter un persona fourni : Budget, Ops, Shopper" })
    expect(screen.queryByRole("region", { name: "Changements en attente" })).toBeNull()
    expect(offered.textContent).not.toMatch(/supprim|rétabli|restaur/i)
    expect(offered.textContent).toContain("Raisonne sur les chiffres que vous lui donnez.")
    await click(within(offered).getByRole("button", { name: "Ajouter Budget" }))
    expect(calls.filter((c) => c.method !== "GET").map((c) => `${c.method} ${c.path}`)).toEqual(["POST /api/v1/personas/budget/restore"])
  })

  it("offers to restore a deleted built-in one, and tells a deletion that failed", async () => {
    host({ personas: [{ id: "coordinator" }], changes: [{ persona: "shopper", builtin: true, state: "deleted" }, { persona: "ops", builtin: true, state: "failed", error: "/x: Permission denied" }] })
    await open("#personas/coordinator")
    const waiting = screen.getByRole("region", { name: "Changements en attente" })
    expect(waiting.textContent).toMatch(/ops.*n’est pas terminée.*Permission denied/)
    expect(within(waiting).getAllByRole("button")).toHaveLength(1)
    await click(within(waiting).getByRole("button", { name: /Rétablir Shopper/ }))
    expect(sent("POST", /shopper\/restore$/)).toHaveLength(1)
    expect(screen.getByRole("region", { name: "Changements en attente" }).textContent).not.toMatch(/shopper/i)
  })
})

describe("Ce qu’une suppression a laissé", () => {
  it("reports a deletion not confirmed here, says nothing is erased, and lets the owner keep the persona", async () => {
    host({ changes: [{ persona: "ops", builtin: true, state: "unmatched" }] })
    await open("#personas/coordinator")
    const waiting = screen.getByRole("region", { name: "Changements en attente" })
    expect(waiting.textContent).toMatch(/ops.*pas été confirmée dans cette installation.*Rien n’est effacé/)
    await click(within(waiting).getByRole("button", { name: "Garder Ops" }))
    expect(sent("DELETE", /personas\/ops\/deletion$/)).toHaveLength(1)
    expect(screen.queryByRole("region", { name: "Changements en attente" })).toBeNull()
    expect(screen.getByRole("status").textContent).toMatch(/Ops est gardé\./)
  })
  it("lists each path left in place with its reason until it is read, a built-in one restorable still", async () => {
    const kept = [{ path: "/home/o/.assistant/shopper", code: "replaced", detail: "x" }, { path: "/home/o/.config/personas/shopper", code: "foreign", detail: "y" }]
    host({ changes: [{ persona: "shopper", builtin: true, state: "deleted", kept }, { persona: "jardin", builtin: false, state: "kept", kept: [{ path: "/c/jardin.db-wal", code: "not_a_file", detail: "z" }] }] })
    await open("#personas/coordinator")
    const waiting = screen.getByRole("region", { name: "Changements en attente" })
    expect(waiting.textContent).toMatch(/\.assistant\/shopper est laissé en place : un autre dossier a pris la place/)
    expect(waiting.textContent).toMatch(/personas\/shopper est laissé en place : il contient autre chose/)
    expect(waiting.textContent).toMatch(/jardin\.db-wal est laissé en place : un fichier était attendu/)
    expect(within(waiting).getByRole("button", { name: "Rétablir Shopper" })).toBeTruthy()
    await click(within(waiting).getByRole("button", { name: "J’ai lu, pour Jardin" }))
    expect(sent("DELETE", /personas\/jardin\/deletion$/)).toHaveLength(1)
  })
  it("says why a persona could not be kept", async () => {
    host({ changes: [{ persona: "ops", builtin: true, state: "unmatched" }], override: (c) => c.method === "DELETE" ? { status: 409, body: { code: "not_a_file" } } : undefined })
    await open("#personas/coordinator")
    const waiting = screen.getByRole("region", { name: "Changements en attente" })
    await click(within(waiting).getByRole("button", { name: "Garder Ops" }))
    expect(within(waiting).getByRole("alert").textContent).toMatch(/déplacez-le à la main/)
  })
})

describe("Le nom affiché, ailleurs que dans Personas", () => {
  const personas = [{ id: "coordinator" }, { id: "shopper", name: "Courses" }]
  const task = { id: "t1", title: "Comparer", kind: "task", state: "todo", revision: 1, creator: { kind: "owner" }, assignee: { kind: "persona", id: "shopper" }, provenance: "owner", created_at: "2026-12-12T19:00:00Z", updated_at: "2026-12-12T19:00:00Z" }
  it("is on the task board and in its choices, Personas never opened", async () => {
    host({ personas, override: (c) => c.path === "/api/v1/tasks" ? { status: 200, body: { items: [task], watermark: 0 } } : undefined })
    await open("#taches")
    await waitFor(() => expect(screen.getAllByText(/Courses/).length).toBeGreaterThan(0))
    expect(screen.queryAllByText(/Shopper/)).toEqual([])
  })
  it("is on the workflows of the persona, opened first", async () => {
    host({ personas, override: (c) => c.path === "/api/v1/workflows" ? { status: 200, body: { items: [{ id: "colis", state: "enabled", mode: "single", active_version: 1, persona: "shopper", subscriptions: [], failure_streak: 0, sentence: "Suit les colis" }], watermark: 0 } } : undefined })
    await open("#workflows")
    await waitFor(() => expect(screen.getAllByTitle("Courses").length).toBeGreaterThan(0))
    expect(screen.queryByTitle("Shopper")).toBeNull()
  })
})
