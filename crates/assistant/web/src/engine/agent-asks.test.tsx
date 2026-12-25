// @vitest-environment jsdom
import { act, cleanup, fireEvent, render } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { EngineToday } from "./today"
import { EngineWork } from "./work"
import type { EngineTask } from "./api"

// An outside agent's permission questions (crates/assistant/src/web/agent_asks.rs): answered on the task's page,
// marked on the board and counted in Aujourd'hui.

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })

const task: EngineTask = {
  id: "t1", title: "Shelf", description: "Range", kind: "task", category: "agent", state: "running",
  assignee: { kind: "persona", id: "coordinator" }, creator: { kind: "persona", id: "coordinator" }, provenance: "external",
  agent: { id: "helper", name: "Helper", mode_wanted: "own" }, revision: 2,
}
const ask = {
  id: "a1", task_id: "t1", task_title: "Shelf", agent: "Helper", can_allow: true, asked_at: "2026-12-25T10:00:00Z",
  expires_at: "2026-12-25T11:00:00Z", parts: [{ label: "Titre", text: "Run" }, { label: "Commande", text: "ls ⟨U+202E⟩ /srv\n" + "x\n".repeat(80) + "END" }],
}

let asks: unknown[]
let decided: unknown[]
let detail: Record<string, unknown>
let posts: { path: string; body: unknown; headers: Record<string, string> }[]
let answer: () => Response

beforeEach(() => {
  Element.prototype.getAnimations ??= () => []
  asks = [ask]; decided = []; posts = []
  detail = { ...task, required_rights: [], evidence: [] }
  answer = () => { asks = []; return json({ allowed: true }) }
  location.hash = "#taches/t1"
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input)
    if (init?.method === "POST") {
      posts.push({ path, body: JSON.parse(String(init.body)), headers: init.headers as Record<string, string> })
      return answer()
    }
    if (path === "/api/v1/agent-asks") return json({ asks, decided })
    if (path === "/api/v1/tasks/t1") return json(detail)
    return new Response("", { status: 404 })
  }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.useRealTimers() })

const settle = () => act(async () => { for (let i = 0; i < 10; i++) await Promise.resolve() })
const page = () => render(<EngineWork tasks={[task]} at={new Date()} reread={() => {}} onSignedOut={() => {}} />)
const button = (name: string) => Array.from(document.querySelectorAll("button")).find((b) => b.textContent?.trim() === name)

describe("an agent's question on the task page", () => {
  it("shows the whole call and sends one answer", async () => {
    page(); await settle()
    const panel = document.querySelector('[data-section="agent-asks"]')!
    expect(panel.textContent).toContain("Helper attend votre accord")
    expect(panel.textContent).toContain("ls ⟨U+202E⟩ /srv")
    expect(panel.textContent).toContain("END")
    await act(async () => { fireEvent.click(button("Autoriser une fois")!) })
    await settle()
    expect(posts).toEqual([{ path: "/api/v1/agent-asks/a1/answer", body: { task_id: "t1", allow: true }, headers: expect.objectContaining({ "x-assistant-request": "1" }) }])
    expect(button("Autoriser une fois")).toBeUndefined()
  })

  it("offers only the refusal, with the reason, when it may not be allowed", async () => {
    asks = [{ ...ask, can_allow: false, why_not: "La demande n’est pas montrée en entier" }]
    page(); await settle()
    expect(button("Autoriser une fois")).toBeUndefined()
    expect(document.body.textContent).toContain("La demande n’est pas montrée en entier")
    await act(async () => { fireEvent.click(button("Refuser")!) })
    expect(posts[0].body).toEqual({ task_id: "t1", allow: false })
  })

  it("says what happened when the question no longer waits", async () => {
    answer = () => {
      asks = []
      return new Response(JSON.stringify({ code: "ask_gone", errors: [{ message: "Sans réponse à temps : refusé." }] }), { status: 409, headers: { "content-type": "application/problem+json" } })
    }
    page(); await settle()
    await act(async () => { fireEvent.click(button("Autoriser une fois")!) })
    await settle()
    expect(document.body.textContent).toContain("Sans réponse à temps : refusé.")
    expect(button("Autoriser une fois")).toBeUndefined()
  })

  it("appears without a reload, and lists what was allowed and refused", async () => {
    vi.useFakeTimers()
    asks = []
    page(); await settle()
    expect(button("Refuser")).toBeUndefined()
    asks = [ask]; decided = [{ task_id: "t1", what: "Run ls", allowed: true, by: "vous" }, { task_id: "other", what: "Elsewhere", allowed: true, by: "vous" }]
    await act(async () => { await vi.advanceTimersByTimeAsync(4_500) })
    expect(button("Refuser")).toBeDefined()
    expect(document.body.textContent).toContain("Run ls")
    expect(document.body.textContent).not.toContain("Elsewhere")
  })

  it("keeps the list once the work has ended", async () => {
    asks = []
    detail = { ...detail, state: "done", result: { answer: "ok", tools: [], permissions: [{ what: "Run rm", allowed: false, by: "délai" }] } }
    page(); await settle()
    const list = document.querySelector('[data-section="agent-permissions"]')!
    expect(list.textContent).toContain("Refusé · délai · Run rm")
  })
})

describe("a waiting question elsewhere", () => {
  it("marks the board's card", async () => {
    location.hash = "#taches"
    render(<EngineWork tasks={[task]} asks={[ask]} at={new Date()} reread={() => {}} onSignedOut={() => {}} />); await settle()
    expect(document.querySelector('[data-task-id="t1"]')!.textContent).toContain("Attend votre accord")
  })

  it("is counted and listed in Aujourd’hui", async () => {
    render(<EngineToday data={{ tasks: [task], cards: [], asks: [ask], at: new Date() }} reread={() => {}} onSignedOut={() => {}} />); await settle()
    expect(document.querySelector("h1")!.textContent).toBe("1 chose vous attend.")
    expect(document.querySelector('[data-section="today-ask"] a')!.getAttribute("href")).toBe("#taches/t1")
  })
})
