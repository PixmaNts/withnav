// @vitest-environment jsdom
import { act, cleanup, fireEvent, render } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { EngineToday } from "./today"
import { EngineWork } from "./work"
import type { EngineTask } from "./api"

// An outside agent's permission questions (crates/assistant/src/web/questions.rs): answered on the task's page,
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

/** The questions route's row for one of them. */
const waiting = (a: typeof ask) => ({ id: `agent:${a.id}`, from: a.agent, text: `Attend votre accord : ${a.task_title}`, href: `#taches/${a.task_id}`, kind: "agent" as const, detail: a })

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
    if (path.split("?")[0] === "/api/v1/questions") return asks ? json({ items: (asks as (typeof ask)[]).map(waiting), decided }) : new Response("", { status: 500 })
    if (path === "/api/v1/tasks/t1") return json(detail)
    return new Response("", { status: 404 })
  }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.useRealTimers() })

const settle = () => act(async () => { for (let i = 0; i < 10; i++) await Promise.resolve() })
const page = () => render(<EngineWork tasks={[task]} at={new Date()} reread={() => {}} onSignedOut={() => {}} />)
const button = (name: string) => Array.from(document.querySelectorAll("button")).find((b) => b.textContent?.trim() === name)
const panel = () => document.querySelector('[data-section="agent-asks"]')!
/** The box a question is read and answered in. */
const box = () => document.querySelector('[data-section="question-box"]')
const open = () => act(async () => { fireEvent.click(button("Voir la demande")!) })
const press = async (name: string) => { await act(async () => { fireEvent.click(button(name)!) }); await settle() }

describe("an agent's question on the task page", () => {
  it("shows the whole call and sends one answer", async () => {
    page(); await settle()
    await open()
    expect(box()!.textContent).toContain("Helper attend votre accord")
    expect(box()!.textContent).toContain("ls ⟨U+202E⟩ /srv")
    expect(box()!.textContent).toContain("END")
    await press("Autoriser une fois")
    expect(posts).toEqual([{ path: "/api/v1/questions/agent%3Aa1", body: { reply: "allow" }, headers: expect.objectContaining({ "x-assistant-request": "1" }) }])
    expect(box()).toBeNull()
    expect(button("Voir la demande")).toBeUndefined()
  })

  it("lays out the whole call before the buttons, cutting nothing", async () => {
    page(); await settle()
    await open()
    const texts = Array.from(box()!.querySelectorAll("pre"))
    expect(texts).toHaveLength(2)
    for (const text of texts) {
      // The box itself scrolls; nothing between it and the call cuts it.
      for (let node: Element | null = text; node && node !== box(); node = node.parentElement) {
        expect(node.getAttribute("class") ?? "").not.toMatch(/max-h-|overflow-(auto|hidden|scroll|y-)|line-clamp|truncate/)
      }
      expect(text.compareDocumentPosition(button("Autoriser une fois")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    }
  })

  it("announces how many questions wait", async () => {
    vi.useFakeTimers()
    asks = []
    page(); await settle()
    const status = panel().querySelector('[role="status"]')!
    expect(status.textContent).toBe("Aucune demande n’attend votre accord.")
    asks = [ask, { ...ask, id: "a2" }]
    await act(async () => { await vi.advanceTimersByTimeAsync(4_500) })
    expect(panel().querySelector('[role="status"]')).toBe(status)
    expect(status.textContent).toBe("2 demandes attendent votre accord.")
  })

  it("keeps the questions it had and says so when a read fails", async () => {
    vi.useFakeTimers()
    page(); await settle()
    asks = null as unknown as unknown[]
    await act(async () => { await vi.advanceTimersByTimeAsync(4_500) })
    expect(button("Voir la demande")).toBeDefined()
    expect(document.body.textContent).toContain("Demandes non relues")
  })

  it("offers only the refusal, with the reason, when it may not be allowed", async () => {
    asks = [{ ...ask, can_allow: false, why_not: "La demande n’est pas montrée en entier" }]
    page(); await settle()
    await open()
    expect(button("Autoriser une fois")).toBeUndefined()
    expect(box()!.textContent).toContain("La demande n’est pas montrée en entier")
    await press("Refuser")
    expect(posts[0].body).toEqual({ reply: "refuse" })
  })

  it("never turns an agreement whose reply was lost into a refusal", async () => {
    answer = () => { throw new TypeError("network") }
    page(); await settle()
    await open()
    await press("Autoriser une fois")
    expect(box()!.textContent).toContain("on ne sait pas si c’est fait")
    expect(button("Demander à Bosco ce qu’il en est")).toBeUndefined()
    await press("Autoriser une fois")
    expect(posts.map((post) => post.body)).toEqual(Array(4).fill({ reply: "allow" }))
  })

  it("says what happened when the question no longer waits", async () => {
    answer = () => {
      asks = []
      return new Response(JSON.stringify({ code: "question_gone", errors: [{ message: "Sans réponse à temps : rien n’est accordé." }] }), { status: 409, headers: { "content-type": "application/problem+json" } })
    }
    page(); await settle()
    await open()
    await press("Autoriser une fois")
    expect(panel().textContent).toContain("Sans réponse à temps : rien n’est accordé.")
    expect(button("Voir la demande")).toBeUndefined()
  })

  it("appears without a reload, and lists what was allowed and refused", async () => {
    vi.useFakeTimers()
    asks = []
    page(); await settle()
    expect(button("Voir la demande")).toBeUndefined()
    asks = [ask]; decided = [{ task_id: "t1", what: "Run ls", allowed: true, by: "vous" }, { task_id: "other", what: "Elsewhere", allowed: true, by: "vous" }]
    await act(async () => { await vi.advanceTimersByTimeAsync(4_500) })
    expect(button("Voir la demande")).toBeDefined()
    expect(document.body.textContent).toContain("Run ls")
    expect(document.body.textContent).not.toContain("Elsewhere")
  })

  it("tells the agent's name of the option, the masking and whose answer it was", async () => {
    asks = [{ ...ask, allow_name: "allow all edits", masked: true }]
    decided = [{ task_id: "t1", what: "ls", allowed: true, by: "vous" }]
    page(); await settle()
    await open()
    expect(document.body.textContent).toContain("l’option que l’agent appelle « allow all edits »")
    expect(document.body.textContent).toContain("Un secret est masqué ici")
    expect(document.body.textContent).toContain("Vous avez autorisé · ls")
  })

  it("follows an agent's work past the twelve minutes of an ordinary turn", async () => {
    vi.useFakeTimers()
    asks = []
    page(); await settle()
    await act(async () => { await vi.advanceTimersByTimeAsync(40 * 60_000) })
    detail = { ...detail, state: "done", revision: 3, result: { answer: "Fini.", tools: [] } }
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000) })
    expect(document.body.textContent).toContain("Fini.")
  })

  it("keeps the list once the work has ended", async () => {
    asks = []
    detail = { ...detail, state: "done", result: { answer: "ok", tools: [], permissions: [{ what: "Run rm", allowed: false, by: "délai" }, { what: "Run dd", allowed: false, by: "ignorée" }, { what: "Run cp", allowed: false, by: "vous" }] } }
    page(); await settle()
    const list = document.querySelector('[data-section="agent-permissions"]')!
    expect(Array.from(list.querySelectorAll("li"), (li) => li.textContent)).toEqual(["Sans accord · délai · Run rm", "Sans accord · ignorée · Run dd", "Refusé · vous · Run cp"])
  })
})

describe("a waiting question elsewhere", () => {
  it("sends him to the conversation that asks, from Aujourd’hui", async () => {
    const asked = { id: "conversation:budget:s1", from: "budget", text: "Quelle lampe ?", href: "#conversation/budget/s1", kind: "conversation" as const }
    render(<EngineToday data={{ tasks: [], cards: [], questions: [asked], at: new Date() }} reread={() => {}} onSignedOut={() => {}} />); await settle()
    const row = document.querySelector('[data-section="today-question"]')!
    expect(row.textContent).toContain("Budget attend votre réponse")
    expect(row.textContent).toContain("Quelle lampe ?")
    expect(row.querySelector("a")!.getAttribute("href")).toBe("#conversation/budget/s1")
    expect(row.querySelector("button")).toBeNull()
  })

  it("marks the board's card", async () => {
    location.hash = "#taches"
    render(<EngineWork tasks={[task]} asks={[ask]} at={new Date()} reread={() => {}} onSignedOut={() => {}} />); await settle()
    expect(document.querySelector('[data-task-id="t1"]')!.textContent).toContain("Attend votre accord")
  })

  it("is counted and listed in Aujourd’hui", async () => {
    render(<EngineToday data={{ tasks: [task], cards: [], questions: [waiting(ask)], at: new Date() }} reread={() => {}} onSignedOut={() => {}} />); await settle()
    expect(document.querySelector("h1")!.textContent).toBe("1 chose vous attend.")
    await act(async () => { fireEvent.click(button("Voir la demande")!) })
    expect(document.querySelector('[data-section="question-box"] a')!.getAttribute("href")).toBe("#taches/t1")
    expect(document.querySelector('[data-section="question-box"]')!.textContent).toContain("END")
    await act(async () => { fireEvent.click(button("Ignorer")!) })
    expect(posts).toEqual([expect.objectContaining({ path: "/api/v1/questions/agent%3Aa1", body: { reply: "ignore" } })])
  })
})
