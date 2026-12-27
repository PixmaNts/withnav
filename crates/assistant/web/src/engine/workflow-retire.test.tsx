// @vitest-environment jsdom
import { act, cleanup, fireEvent, render } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { EngineWorkflows } from "./workflows"

// The owner retires a workflow and brings it back from its page (crates/assistant/src/web/retire.rs): a retired
// workflow leaves the list for a folded part, and one POST confirms exactly what was read.

HTMLDialogElement.prototype.showModal ??= function () { this.open = true }
HTMLDialogElement.prototype.close ??= function () { this.open = false }

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })
const problem = (status: number, code: string) => new Response(JSON.stringify({ code }), { status, headers: { "content-type": "application/problem+json" } })

let states: Record<string, string>
let posts: { path: string; body: unknown; headers: Record<string, string> }[]
let refusal: string | null
let answer: Response | null
let reason: string | null
let webhook: boolean
const item = (id: string) => ({
  id, state: states[id], mode: "parallel", active_version: 1, failure_streak: 0,
  subscriptions: webhook ? [{ kind: "webhook.wake", version: 1 }] : [{ kind: "clock.cron", version: 1 }],
  cron: { expression: "0 9 * * *", timezone: "Europe/Paris", catch_up: "once", schedule: "chaque jour à 09:00", state: "scheduled", waiting: 0 },
})

beforeEach(() => {
  states = { actif: "enabled", vieux: "disabled" }
  posts = []; refusal = null; answer = null; reason = null; webhook = false
  location.hash = ""
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input)
    if (init?.method === "POST") {
      posts.push({ path, body: JSON.parse(String(init.body)), headers: init.headers as Record<string, string> })
      if (answer) return answer
      const [, id, action] = /workflows\/([^/]+)\/(retire|restore)$/.exec(path)!
      states[id] = action === "retire" ? "disabled" : "enabled"
      return json({ state: states[id] })
    }
    const retirement = /^\/api\/v1\/workflows\/([^/?]+)\/retirement$/.exec(path)
    if (retirement) return json({ state: states[retirement[1]], active_version: 1, refusal, reason,
      sentences: states[retirement[1]] === "disabled" ? ["La version 1 est remise en service."] : ["Workflows qui l’appellent : parent."] })
    if (path.startsWith("/api/v1/workflows?")) return json({ items: Object.keys(states).map(item), watermark: 0 })
    const one = /^\/api\/v1\/workflows\/([^/?]+)$/.exec(path)
    if (one) return json({ ...item(one[1]), outputs: [] })
    if (path.startsWith("/api/v1/runs")) return json({ items: [], watermark: 0 })
    return new Response(null, { status: 404 })
  }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); location.hash = "" })

const settle = () => act(async () => { for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 0)) })
const q = (selector: string) => document.querySelector<HTMLElement>(selector)
const click = async (selector: string) => { fireEvent.click(q(selector)!); await settle() }
async function mount(id = "") {
  location.hash = id ? `#workflows/${id}` : "#workflows"
  render(<EngineWorkflows onSignedOut={() => {}} proposals={[]} />)
  await settle()
}

describe("retired workflows", () => {
  it("leaves the list for a folded « Retirés » part and is not the page opened first", async () => {
    await mount()
    const folded = q("details[data-section='workflows-retired']") as HTMLDetailsElement
    expect(folded.open).toBe(false)
    expect(folded.querySelector("summary")!.textContent).toContain("Retirés")
    expect(folded.querySelector('[data-workflow-id="vieux"]')).toBeTruthy()
    expect(q('[data-workflow-id="actif"]')!.closest("details[data-section='workflows-retired']")).toBeNull()
    expect(q("[data-workflow-detail]")!.getAttribute("data-workflow-detail")).toBe("actif")
  })

  it("says on a retired page that events are not replayed, and offers no pause or schedule", async () => {
    await mount("vieux")
    expect(q("[data-retired-note]")!.textContent).toContain("ne sont pas rejoués")
    expect(q("[data-section='workflow-pause']")).toBeNull()
    expect(q(".wf-head [data-cron-state]")).toBeNull()
    expect(q(".wf-head")!.textContent).toContain("Retiré")
  })

  it("says what a webhook's refusal means for its sender", async () => {
    webhook = true
    await mount("vieux")
    expect(q("[data-retired-note]")!.textContent).toContain("peut cesser d’envoyer définitivement")
    expect(q("[data-retired-note]")!.textContent).toContain("après la remise en service")
  })

  it("names what is missing when the return is refused", async () => {
    refusal = "assignee_missing"; reason = "Une étape assigne une tâche au persona « shopper », qui n’existe plus."
    await mount("vieux")
    await click('[data-action="restore-open"]')
    expect(q("[data-section='workflow-retire']")!.textContent).toContain("« shopper »")
  })
})

describe("retiring and bringing back", () => {
  it("names what depends on the workflow, then sends exactly what was read and shows it retired", async () => {
    await mount("actif")
    await click('[data-action="retire-open"]')
    expect(q("[data-section='workflow-retire']")!.textContent).toContain("Workflows qui l’appellent : parent.")
    expect(posts).toHaveLength(0)
    await click('[data-action="retire-confirm"]')
    expect(posts).toEqual([{ path: "/api/v1/workflows/actif/retire", body: { state: "enabled", active_version: 1 }, headers: expect.objectContaining({ "x-assistant-request": "1" }) }])
    expect(q("[data-retired-note]")).toBeTruthy()
    expect(q("details[data-section='workflows-retired'] [data-workflow-id='actif']")).toBeTruthy()
  })

  it("brings a retired workflow back", async () => {
    await mount("vieux")
    await click('[data-action="restore-open"]')
    await click('[data-action="restore-confirm"]')
    expect(posts.map((p) => p.path)).toEqual(["/api/v1/workflows/vieux/restore"])
    expect(q("[data-retired-note]")).toBeNull()
  })

  it("gives the reason and no confirmation when the action is refused", async () => {
    refusal = "persona_missing"
    await mount("vieux")
    await click('[data-action="restore-open"]')
    expect(q("[data-section='workflow-retire']")!.textContent).toContain("persona de ce workflow n’existe plus")
    expect(q('[data-action="restore-confirm"]')).toBeNull()
  })

  it("says nothing changed after a conflicting confirmation, and sends it once", async () => {
    answer = problem(409, "workflow_changed")
    await mount("actif")
    await click('[data-action="retire-open"]')
    await click('[data-action="retire-confirm"]')
    expect(posts).toHaveLength(1)
    expect(q("[data-retire-notice]")!.textContent).toContain("Rien n’a été modifié")
  })
})
