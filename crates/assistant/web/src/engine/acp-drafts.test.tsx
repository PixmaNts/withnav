// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react"

/** The sheet of the Coordinator's acp_agent_draft and Administration's « Agents extérieurs ». A fake host. */
type Call = { method: string; path: string; body: string | null; signal?: AbortSignal | null }
let calls: Call[] = []
let agents: object[] = []
let holdTest: Promise<void> | null = null
let revision = "r1"
let answered: object = {}

const draft = { draft: { id: "nav", name: "nav sur main", command: ["ssh", "main", "nav", "acp", "a\u202eb"], folder: "/srv/projet", env: { API_KEY: "{secret:nav_key}" }, mode: "bypass", base_revision: "r1" }, saved: false, next: "" }
const tried = { agent: "nav", version: "0.16", modes: ["default"], bypass: false, sign_in_needed: false, at: 0 }
const frame = (seq: number, kind: string, payload: unknown) => `id: ${seq}\ndata: ${JSON.stringify({ seq, kind, ts: "2026-12-25T08:00:00Z", payload })}\n\n`
const events = [
  frame(0, "session.start", { agent: "coordinator", model: "mock/mock-model" }),
  frame(1, "turn.start", { turn_id: "t1" }),
  frame(2, "tool.pre_call", { turn_id: "t1", tool_call_id: "a1", name: "acp_agent_draft", args: {} }),
  frame(3, "tool.post_call", { turn_id: "t1", tool_call_id: "a1", name: "acp_agent_draft", status: "ok", output: JSON.stringify(draft) }),
  frame(4, "turn.end", { turn_id: "t1", outcome: "done" }),
].join("")

function host() {
  calls = []
  agents = []
  holdTest = null
  revision = "r1"
  answered = tried
  localStorage.clear()
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const p = new URL(String(input), "http://127.0.0.1:8711").pathname
    calls.push({ method: init?.method ?? "GET", path: p, body: typeof init?.body === "string" ? init.body : null, signal: init?.signal })
    const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": status < 400 ? "application/json" : "application/problem+json" } })
    if (p.startsWith("/api/v1/admin/acp-agents-test")) { await holdTest; return json(200, { ok: true, path: "/usr/bin/ssh", tried: answered }) }
    if (p.startsWith("/api/v1/admin/acp-agents")) return json(init?.method === "POST" ? 201 : 200, { revision, agents })
    if (p === "/api/v1/session") return json(200, { via: "cookie" })
    if (p === "/api/v1/tasks" || p === "/api/v1/cards") return json(200, { items: [], watermark: 0 })
    if (p === "/api/v1/timers") return json(200, { timers: [] })
    if (p === "/api/v1/notices") return json(200, { notices: [] })
    if (p === "/api/v1/personas") return json(200, { personas: [{ id: "coordinator" }] })
    const m = p.match(/^\/api\/v1\/personas\/([^/]+)\/(.*)$/)
    if (!m) return json(404, { code: "not_found" })
    const [, persona, rest] = m
    if (rest === "conversations") return json(200, { sessions: [{ id: "c1", title: "Agents", live: false }] })
    if (rest === "conversations/c1/events") return new Response(events, { status: 200, headers: { "content-type": "text/event-stream" } })
    if (rest.endsWith("/events")) return new Response("", { status: 200, headers: { "content-type": "text/event-stream" } })
    if (/^conversations\/\w+$/.test(rest)) return json(200, { session_id: rest.slice(14), actor_state: "stopped", agent: persona, model: "mock/mock-model", current_seq: 30, read_only: false })
    if (rest.startsWith("tools")) return json(200, { persona, root: "/r", tools: [], conversation: null })
    if (rest === "models") return json(200, { models: [] })
    if (rest.startsWith("memory")) return json(200, { persona, enabled: false, facts: [] })
    return json(404, { code: "not_found" })
  }))
}

const settle = () => act(async () => { for (let i = 0; i < 10; i++) await new Promise((r) => setTimeout(r, 0)) })
/** The page holds French punctuation to its line with non-breaking spaces: read as plain text. */
const said = (e: Element | null | undefined) => e?.textContent?.replace(/\u00a0/g, " ")
const argv = () => [...document.querySelectorAll("[data-argv] li")].map((li) => li.textContent)
const posts = (path: string) => calls.filter((c) => c.path === path && c.method === "POST")
// The sheet is a portal outside the page's landmarks: its buttons are found by their words.
const press = async (name: string) => { fireEvent.click([...document.querySelectorAll("button")].find((b) => b.textContent === name)!); await settle() }

beforeEach(host)
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

async function openSheet() {
  location.hash = "conversation/coordinator/c1"
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
  fireEvent.click(document.querySelector("button[data-acp-draft-call]")!)
  await settle()
}

describe("the sheet of a proposed agent", () => {
  it("shows the whole command, starts nothing before the click, then saves what was read", async () => {
    await openSheet()
    expect(argv()).toEqual(['"ssh"', '"main"', '"nav"', '"acp"', '"a\\u202eb"'])
    expect(said(document.body)).toContain("Jamais essayé.")
    expect(said(document.body)).toContain("Bosco ne l’enferme pas")
    expect(calls.filter((c) => c.method !== "GET")).toEqual([])

    await press("Essayer")
    expect(JSON.parse(posts("/api/v1/admin/acp-agents-test")[0].body!)).toEqual({ command: draft.draft.command, folder: "/srv/projet", env: draft.draft.env })
    expect(said(document.body)).toContain("il garde son propre mode")

    await press("Enregistrer")
    expect(JSON.parse(posts("/api/v1/admin/acp-agents")[0].body!)).toEqual({ revision: "r1", agent: { id: "nav", name: "nav sur main", command: draft.draft.command, folder: "/srv/projet", env: draft.draft.env, mode: "bypass" } })
    expect(said(document.body)).toContain("Enregistré depuis cette page.")
  })

  it("gives the try up when the command is edited", async () => {
    await openSheet()
    let release = () => {}
    holdTest = new Promise<void>((done) => { release = done })
    await press("Essayer")
    fireEvent.change(screen.getByLabelText("Arguments (un par ligne)"), { target: { value: "main\nnav" } })
    expect(posts("/api/v1/admin/acp-agents-test")[0].signal?.aborted).toBe(true)
    release()
    await settle()
    expect(said(document.body)).toContain("Jamais essayé.")
    expect(argv()).toEqual(['"ssh"', '"main"', '"nav"'])
  })
})

const type = (label: string | RegExp, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } })
const stored = (id: string) => ({ id, name: id, command: ["nav"], folder: "/srv", env: {}, mode: "bypass", enabled: true })

describe("what the sheet keeps and drops", () => {
  it("says nothing of the modes of an agent that asks to be signed in", async () => {
    answered = { ...tried, modes: [], sign_in_needed: true }
    await openSheet()
    await press("Essayer")
    expect(said(document.body)).toContain("ses modes ne sont pas connus")
    expect(said(document.body)).not.toMatch(/ne propose pas le bypass/i)
  })

  it("keeps a successful try when only the name or the identifier changes, and shows the folder as it is", async () => {
    answered = { ...tried, modes: ["default", "plan"] }
    await openSheet()
    await press("Essayer")
    type("Nom", "autre nom")
    type("Identifiant", "autre")
    expect(said(document.body)).toContain("Essayé le")
    expect(screen.getByRole("option", { name: "plan", hidden: true })).toBeTruthy()
    type(/^Dossier/, "/srv/a\u202eb")
    expect(said(document.body)).toContain('"/srv/a\\u202eb"')
  })

  it("unticks « Remplacer » when the identifier changes", async () => {
    agents = [stored("nav"), stored("two")]
    await openSheet()
    const box = () => screen.queryByRole("checkbox", { name: /Remplacer/, hidden: true }) as HTMLInputElement | null
    fireEvent.click(box()!)
    expect(box()!.checked).toBe(true)
    type("Identifiant", "libre")
    expect(box()).toBeNull()
    type("Identifiant", "two")
    expect(box()!.checked).toBe(false)
    await press("Enregistrer")
    expect(calls.filter((c) => c.method !== "GET")).toEqual([])
    fireEvent.click(box()!)
    await press("Enregistrer")
    expect(calls.find((c) => c.method === "PUT")!.path).toBe("/api/v1/admin/acp-agents/two")
  })

  it("saves nothing on agents that changed since the proposal, until prepared again", async () => {
    revision = "r2"
    await openSheet()
    expect(said(document.body)).toContain("Les agents ont changé depuis cette proposition.")
    await press("Enregistrer")
    expect(posts("/api/v1/admin/acp-agents")).toEqual([])
    await press("Préparer à nouveau")
    await press("Enregistrer")
    expect(JSON.parse(posts("/api/v1/admin/acp-agents")[0].body!).revision).toBe("r2")
  })
})

describe("Administration › Agents extérieurs", () => {
  it("shows each argument, says an agent was never tried, and pauses it on the revision read", async () => {
    agents = [{ id: "nav", name: "nav", command: ["nav", "acp", ""], folder: "/srv", env: {}, mode: "bypass", enabled: true }]
    const { AcpScreen } = await import("./admin/acp")
    render(<AcpScreen onSignedOut={() => {}} notify={() => {}} />)
    await settle()
    expect(argv()).toEqual(['"nav"', '"acp"', '""'])
    expect(said(document.body)).toContain("Jamais essayé.")
    expect(calls.filter((c) => c.method !== "GET")).toEqual([])
    fireEvent.click(screen.getByRole("switch", { name: "Activer nav" }))
    await settle()
    const patch = calls.find((c) => c.method === "PATCH")!
    expect([patch.path, JSON.parse(patch.body!)]).toEqual(["/api/v1/admin/acp-agents/nav", { revision: "r1", enabled: false }])
  })
})
