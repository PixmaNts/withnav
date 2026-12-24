// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"

/**
 * The sheet of the Coordinator's mcp_draft (crates/assistant/src/mcp_sheet.rs): the token is typed there and sent to
 * the test and the save only, the tools are ticked after a test, and only « Enregistrer » writes. A fake host.
 */
type Call = { method: string; path: string; body: string | null }
let calls: Call[] = []
let revision = "r1"
let declared: object[] = []
const TOKEN = "owner-token-typed-in-the-sheet"

const draft = { draft: { id: "camofox", url: "https://camofox.example/mcp", origin: "https://camofox.example", token_header: "Authorization", headers: {}, tools: ["browse"], persona: "coordinator", base_revision: "r1" }, saved: false, next: "" }
const frame = (seq: number, kind: string, payload: unknown) => `id: ${seq}\ndata: ${JSON.stringify({ seq, kind, ts: "2026-12-12T08:00:00Z", payload })}\n\n`
const events = () => [
  frame(0, "session.start", { agent: "coordinator", model: "mock/mock-model" }),
  frame(1, "turn.start", { turn_id: "t1" }),
  frame(2, "tool.pre_call", { turn_id: "t1", tool_call_id: "m1", name: "mcp_draft", args: {} }),
  frame(3, "tool.post_call", { turn_id: "t1", tool_call_id: "m1", name: "mcp_draft", status: "ok", output: JSON.stringify(draft) }),
  frame(4, "turn.end", { turn_id: "t1", outcome: "done" }),
].join("")

type Answer = { status: number; body: unknown }
let tested: Answer = { status: 200, body: { ok: true, tools: ["browse", "click"] } }
let installed: Answer = { status: 201, body: { id: "camofox", secret: "mcp_camofox", not_in_service: [] } }
function host() {
  calls = []
  revision = "r1"
  declared = []
  tested = { status: 200, body: { ok: true, tools: ["browse", "click"] } }
  installed = { status: 201, body: { id: "camofox", secret: "mcp_camofox", not_in_service: [] } }
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const c: Call = { method: init?.method ?? "GET", path: url.pathname, body: typeof init?.body === "string" ? init.body : null }
    calls.push(c)
    const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": status < 400 ? "application/json" : "application/problem+json" } })
    const p = url.pathname
    if (p === "/api/v1/admin/mcp") return json(200, { revision, applies: "next_message", servers: declared })
    if (p === "/api/v1/admin/mcp-test") return json(tested.status, tested.body)
    if (p === "/api/v1/admin/mcp-install") return json(installed.status, installed.body)
    if (p === "/api/v1/session") return json(200, { via: "cookie" })
    if (p === "/api/v1/tasks" || p === "/api/v1/cards") return json(200, { items: [], watermark: 0 })
    if (p === "/api/v1/timers") return json(200, { timers: [] })
    if (p === "/api/v1/notices") return json(200, { notices: [] })
    if (p === "/api/v1/personas") return json(200, { personas: [{ id: "coordinator" }, { id: "shopper" }] })
    const m = p.match(/^\/api\/v1\/personas\/([^/]+)\/(.*)$/)
    if (!m) return json(404, { code: "not_found" })
    const [, persona, rest] = m
    if (rest === "conversations") return json(200, { sessions: [{ id: "c1", title: "Réglages", live: false }] })
    if (rest === "conversations/c1/events") return new Response(events(), { status: 200, headers: { "content-type": "text/event-stream" } })
    if (rest.endsWith("/events")) return new Response("", { status: 200, headers: { "content-type": "text/event-stream" } })
    if (/^conversations\/\w+$/.test(rest)) return json(200, { session_id: rest.slice(14), actor_state: "stopped", agent: persona, model: "mock/mock-model", current_seq: 30, read_only: false })
    if (rest.startsWith("tools")) return json(200, { persona, root: "/r", tools: [], conversation: null })
    if (rest === "models") return json(200, { models: [] })
    if (rest.startsWith("memory")) return json(200, { persona, enabled: false, facts: [] })
    return json(404, { code: "not_found" })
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
const posts = (path: string) => calls.filter((c) => c.path === path).map((c) => JSON.parse(c.body!))
const writes = () => calls.filter((c) => c.method !== "GET")

async function openSheet() {
  await open()
  const ctx = await screen.findByRole("complementary", { name: "Contexte de la conversation" })
  const item = await waitFor(() => { const el = ctx.querySelector<HTMLElement>('[data-mcp-draft-call="m1"]'); expect(el).toBeTruthy(); return el! })
  fireEvent.click(item)
  await settle()
  return document.querySelector<HTMLElement>('[data-section="mcp-draft-sheet"]')!
}
const button = (name: string) => [...document.querySelectorAll<HTMLButtonElement>('[data-section="mcp-draft-sheet"] button')].find((b) => b.textContent === name)
const press = async (name: string) => { fireEvent.click(button(name)!); await settle() }
const typeToken = (value: string) => fireEvent.change(screen.getByLabelText(/^Jeton/), { target: { value } })
const box = (name: string) => screen.getByLabelText(name) as HTMLInputElement
const save = () => button("Enregistrer")!

beforeEach(() => { localStorage.clear(); sessionStorage.clear(); host() })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("the sheet of a proposed MCP server", () => {
  it("shows the server and writes nothing before a press", async () => {
    const sheet = await openSheet()
    expect(said(sheet)).toContain("Serveur MCP proposé : camofox")
    expect(said(sheet)).toContain("https://camofox.example/mcp")
    expect((screen.getByLabelText(/^Jeton/) as HTMLInputElement).type).toBe("password")
    expect(writes()).toEqual([])
    expect(save().disabled).toBe(true)
  })

  it("tests with the typed token, ticks only what was asked, and saves what is ticked", async () => {
    const sheet = await openSheet()
    typeToken(TOKEN)
    await press("Tester")
    expect(posts("/api/v1/admin/mcp-test")).toEqual([{ id: "camofox", url: "https://camofox.example/mcp", headers: {}, token_header: "Authorization", token: TOKEN }])
    expect(box("browse").checked).toBe(true)
    expect(box("click").checked).toBe(false)
    expect((screen.getByLabelText("Qui reçoit ces outils") as HTMLSelectElement).value).toBe("coordinator")
    fireEvent.click(box("click"))
    await press("Enregistrer")
    expect(posts("/api/v1/admin/mcp-install")).toEqual([{ id: "camofox", url: "https://camofox.example/mcp", headers: {}, token_header: "Authorization", token: TOKEN, revision: "r1", persona: "coordinator", tools: ["browse", "click"], replace: false }])
    expect(said(sheet)).toContain("Enregistré. Jeton rangé dans le secret « mcp_camofox »")
    expect(screen.queryByLabelText(/^Jeton/)).toBeNull()
    // Nothing of the token is kept by the page.
    expect(JSON.stringify({ ...localStorage }) + JSON.stringify({ ...sessionStorage }) + document.body.innerHTML).not.toContain(TOKEN)
  })

  it.each([
    ["token_refused", "Jeton refusé par le serveur (401 ou 403)."],
    ["unreachable", "Pas de réponse à cette adresse."],
    ["not_mcp", "Cette adresse ne répond pas comme un serveur MCP."],
    ["certificate", "Certificat refusé"],
    ["redirected", "Le serveur renvoie vers une autre adresse"],
    ["oauth", "Ce serveur demande une connexion OAuth, que Bosco ne sait pas faire."],
  ])("says what is wrong: %s", async (problem, words) => {
    const sheet = await openSheet()
    tested = { status: 200, body: { ok: false, problem } }
    typeToken(TOKEN)
    await press("Tester")
    expect(said(sheet)).toContain(words)
    expect(save().disabled).toBe(true)
  })

  it("replaces a declared server only when told to, and keeps an existing secret", async () => {
    declared = [{ id: "camofox" }]
    const sheet = await openSheet()
    typeToken(TOKEN)
    await press("Tester")
    expect(save().disabled).toBe(true)
    fireEvent.click(box("Remplacer le serveur « camofox » déjà déclaré"))
    installed = { status: 201, body: { id: "camofox", secret: "mcp_camofox_2", not_in_service: [] } }
    await press("Enregistrer")
    expect(posts("/api/v1/admin/mcp-install")[0].replace).toBe(true)
    expect(said(sheet)).toContain("mcp_camofox_2")
  })

  it("says a stale proposal and prepares it again on the present state", async () => {
    revision = "r2"
    const sheet = await openSheet()
    expect(said(sheet)).toContain("Les serveurs MCP ont changé depuis cette proposition.")
    expect(button("Enregistrer")).toBeUndefined()
    await press("Préparer à nouveau")
    typeToken(TOKEN)
    await press("Tester")
    await press("Enregistrer")
    expect(posts("/api/v1/admin/mcp-install")[0].revision).toBe("r2")
  })

  it("says a refused save wrote nothing", async () => {
    const sheet = await openSheet()
    typeToken(TOKEN)
    await press("Tester")
    installed = { status: 422, body: { code: "token_refused", errors: [] } }
    await press("Enregistrer")
    expect(said(sheet)).toContain("Rien n’a été enregistré")
    expect(said(sheet)).toContain("Jeton refusé")
  })

  it("is dismissed without a write", async () => {
    await openSheet()
    await press("Écarter")
    expect(writes()).toEqual([])
  })
})
