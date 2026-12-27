// @vitest-environment jsdom
import { act, cleanup, fireEvent, render } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { EngineWorkflows } from "./workflows"

// The owner cancels one run from its page (crates/assistant/src/web/cancel.rs): what it acts on is read and shown,
// then one POST without a body is sent.

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })
const problem = (status: number, code: string) => new Response(JSON.stringify({ code }), { status, headers: { "content-type": "application/problem+json" } })

const RUN = "event:1:tri"
let run: Record<string, unknown>
let posts: { path: string; body: unknown; headers: Record<string, string> }[]
let gets: string[]
let route: boolean
let answer: (() => Response) | null

beforeEach(() => {
  Element.prototype.getAnimations ??= () => []
  run = { id: RUN, workflow_id: "tri", definition_version: 1, state: "waiting", event_kind: "owner.note@1", occurred_at: "2026-12-22T09:00:00Z" }
  posts = []; gets = []; route = true; answer = null
  location.hash = "#workflows/tri"
  const workflow = { id: "tri", state: "enabled", mode: "parallel", active_version: 1, failure_streak: 0, subscriptions: [{ kind: "owner.note", version: 1 }] }
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input)
    if (init?.method === "POST") {
      posts.push({ path, body: init.body, headers: init.headers as Record<string, string> })
      if (answer) return answer()
      run = run.state === "running" ? { ...run, cancel_requested: true, failure_cause: "cancelled_by_owner" }
        : { ...run, state: "cancelled", finished_at: "2026-12-22T09:05:00Z", failure_cause: "cancelled_by_owner" }
      return json({ state: run.state, cancel_requested: run.state === "running" })
    }
    gets.push(path)
    if (path === `/api/v1/runs/${encodeURIComponent(RUN)}/cancellation`) {
      return route ? json({ state: run.state, cancel_requested: run.state === "running" && run.cancel_requested === true, refusal: null, sentences: ["Questions en attente : 1. Elles seront retirées."] }) : problem(404, "not_found")
    }
    if (path === `/api/v1/runs/${encodeURIComponent(RUN)}`) return json({ ...run, path: [], outputs: [], effects: [], truncated: false })
    if (path.startsWith("/api/v1/runs?")) return json({ items: [run], watermark: 0 })
    if (path.startsWith("/api/v1/workflows?")) return json({ items: [workflow], watermark: 0 })
    if (path === "/api/v1/workflows/tri") return json({ ...workflow, outputs: [] })
    return new Response(null, { status: 404 })
  }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); location.hash = "" })

const settle = () => act(async () => { for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 0)) })
const q = (selector: string) => document.querySelector<HTMLElement>(selector)
const click = async (selector: string) => { fireEvent.click(q(selector)!); await settle() }
/** The run shown beside the canvas. */
async function mount() {
  render(<EngineWorkflows onSignedOut={() => {}} proposals={[]} />)
  await settle()
  fireEvent.change(q("#wf-run-select")!, { target: { value: RUN } })
  await settle()
}

describe("cancelling a run", () => {
  it("shows what it acts on, sends one request without a body, and reads the run, the list and the workflow again", async () => {
    await mount()
    expect(q('[data-action="run-cancel-open"]')!.textContent).toContain("Annuler cette exécution…")
    await click('[data-action="run-cancel-open"]')
    expect(q("[data-section='run-cancel']")!.textContent).toContain("Questions en attente : 1")
    expect(posts).toHaveLength(0)
    gets = []
    await click('[data-action="run-cancel-confirm"]')
    expect(posts).toEqual([{ path: `/api/v1/runs/${encodeURIComponent(RUN)}/cancel`, body: undefined, headers: expect.objectContaining({ "x-assistant-request": "1" }) }])
    for (const path of [`/api/v1/runs/${encodeURIComponent(RUN)}`, "/api/v1/workflows/tri"]) expect(gets).toContain(path)
    expect(gets.some((path) => path.startsWith("/api/v1/runs?"))).toBe(true)
    expect(q("article[aria-label^='Exécution']")!.textContent).toMatch(/annulée par vous le .*22 déc/)
    expect(q("article[aria-label^='Exécution']")!.textContent).not.toContain("cancelled_by_owner")
    expect(q('[data-action="run-cancel-open"]')).toBeNull()
  })

  it("says that a running run ends after its step, that nothing done is undone, and offers no second request", async () => {
    run.state = "running"
    await mount()
    await click('[data-action="run-cancel-open"]')
    await click('[data-action="run-cancel-confirm"]')
    const said = q("[data-section='run-cancel']")!.textContent!
    expect(said).toContain("L’arrêt est demandé : l’étape en cours se termine d’abord")
    expect(said).toContain("n’est pas annulé")
    expect(q('[data-action="run-cancel-open"]')).toBeNull()
  })

  it("still offers to end a run asked to stop that nobody executes", async () => {
    run = { ...run, cancel_requested: true }
    await mount()
    expect(q("[data-section='run-cancel']")!.textContent).not.toContain("l’étape en cours")
    expect(q('[data-action="run-cancel-open"]')).toBeTruthy()
  })

  it("works from the history too", async () => {
    render(<EngineWorkflows onSignedOut={() => {}} proposals={[]} />)
    await settle()
    await click('[data-action="runs-tab"]')
    await click('[data-action="run-open"]')
    await click('[data-action="run-cancel-open"]')
    await click('[data-action="run-cancel-confirm"]')
    expect(q('[data-action="run-open"]')!.textContent).toContain("Annulée")
    expect(q("article[aria-label^='Exécution']")!.textContent).toContain("annulée par vous")
  })

  it("offers nothing for a finished run, or on a host without the route", async () => {
    run = { ...run, state: "succeeded" }
    await mount()
    expect(q("[data-section='run-cancel']")).toBeNull()
    expect(gets.some((path) => path.endsWith("/cancellation"))).toBe(false)
    cleanup()
    run = { ...run, state: "waiting" }; route = false
    await mount()
    expect(q("[data-section='run-cancel']")).toBeNull()
  })

  it("names a held run and offers to cancel it", async () => {
    run = { ...run, state: "held" }
    await mount()
    expect(q("#wf-run-select")!.textContent).toContain("Retenue")
    expect(q("[data-action='run-cancel-open']")).toBeTruthy()
  })

  it("says so when the run ended first, or when the answer was lost, and never sends again", async () => {
    answer = () => problem(409, "run_finished")
    await mount()
    await click('[data-action="run-cancel-open"]')
    await click('[data-action="run-cancel-confirm"]')
    expect(q("[data-run-cancel-notice]")!.textContent).toContain("déjà terminée")
    answer = () => { throw new TypeError("network") }
    await click('[data-action="run-cancel-open"]')
    await click('[data-action="run-cancel-confirm"]')
    expect(q("[data-run-cancel-notice]")!.textContent).toContain("on ne sait pas")
    expect(posts).toHaveLength(2)
  })

  it("never presents as cancelled a run stopped with an unknown outcome, nor as yours a cancellation you did not ask", async () => {
    run = { ...run, state: "stopped", failure_cause: "cancelled_by_owner" }
    await mount()
    let said = q("article[aria-label^='Exécution']")!.textContent!
    expect(said).toContain("une issue inconnue")
    expect(said).not.toContain("annulée par vous")
    cleanup()
    run = { ...run, state: "cancelled", failure_cause: undefined, finished_at: "2026-12-22T09:05:00Z" }
    await mount()
    said = q("article[aria-label^='Exécution']")!.textContent!
    expect(said).toContain("annulée sans demande de votre part")
  })

  it("says a run was stopped because the home was restored", async () => {
    run = { ...run, state: "stopped", finished_at: "2026-12-22T09:05:00Z", failure_cause: "home_restored" }
    await mount()
    expect(document.body.textContent).toContain("arrêtée au premier démarrage après une restauration")
    expect(document.body.textContent).not.toContain("home_restored")
  })
})
