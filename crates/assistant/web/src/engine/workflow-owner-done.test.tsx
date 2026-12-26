// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { activatable, listWorkflows, ownerDoneBinding, type EngineCard, type GraphNode, type WorkflowItem } from "./api"
import { cardDefinitions, parseDefinition } from "./definition"
import { answerAndDescribe, CardView } from "./cards"
import { nodeDescription, nodeRunStatus } from "./workflow-canvas"
import { EngineWorkflows, OwnerDoneStatus } from "./workflows"

// A workflow started once when the owner finishes one ordinary task to do, at the revision it had
// before (kanban.owner_done@1 in the workflow-tasks skill).
const TASK = "task-7f3a"
const definition = {
  lang: 1, kind: "workflow", id: "after-task", persona: "coordinator", mode: "parallel", sensitivity: "private", inputs: [],
  subscribe: [{ event: "kanban.owner_done@1", task_id: TASK, revision: 2 }], limits: { allowance_s: 60 },
  outputs: { hour: { type: "integer" } }, steps: [{ id: "wake", output: { hour: "dates.hour(now)" } }],
}
const lookup = { id: "lookup", tool: { server: "fixture", name: "lookup", arguments: { value: "'N0'" }, result: { matched: { type: "boolean" } } } }
const ask = { id: "sum", agent: { goal: "Say done.", arguments: {}, tools: [], max_turns: 1, max_output_tokens: 32, timeout_s: 10 } }
const cardOf = (body: object, added: string[] = [], state = "pending"): EngineCard => ({
  id: "card-done", state, subject: { kind: "change", change_id: "change-done" },
  request: { target: { kind: "workflow", id: "after-task" }, base_hash: null, proposed_hash: "a".repeat(64), rights_delta: { added, removed: [] } },
  options: ["approve"], urgent: false, binding: "b".repeat(64), created_at: "2026-12-12T22:00:00Z", expires_at: "2099-12-12T22:00:00Z",
  change: { target_kind: "workflow", target_id: "after-task", version: 1, proposed_hash: "a".repeat(64), rights_delta: { added, removed: [] },
    affected_readers: [], sentence: `Une fois, quand vous terminez la tâche ${TASK} (révision 2) : écrit hour = dates.hour(now).`, definition: JSON.stringify(body, null, 2) },
})
const item = (owner_done: WorkflowItem["owner_done"], state = "enabled"): WorkflowItem => ({
  id: "after-task", state, mode: "parallel", active_version: 1, subscriptions: [{ kind: "kanban.owner_done", version: 1 }], failure_streak: 0, owner_done,
})
const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } })

afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.useRealTimers() })

describe("a workflow started when the owner finishes a task, before activation", () => {
  it("reads the exact task id and revision, and says when it cannot", () => {
    expect(ownerDoneBinding(parseDefinition(JSON.stringify(definition)))).toEqual({ task_id: TASK, revision: 2 })
    expect(ownerDoneBinding(parseDefinition(JSON.stringify({ ...definition, subscribe: [{ event: "owner.note@1" }] })))).toBeUndefined()
    for (const subscribe of [[{ event: "kanban.owner_done@1", task_id: TASK }], [{ event: "kanban.owner_done@1", task_id: "", revision: 2 }],
      [{ event: "kanban.owner_done@1", task_id: TASK, revision: 1.5 }], [definition.subscribe[0], definition.subscribe[0]]]) {
      expect(ownerDoneBinding(parseDefinition(JSON.stringify({ ...definition, subscribe })))).toBeNull()
    }
  })

  it("shows the task, its revision and the limits on the card, asks for no right and activates it", () => {
    const answer = vi.fn(async () => {})
    const card = cardOf(definition)
    expect(activatable(cardDefinitions(card))).toBe(true)
    render(<CardView card={card} onAnswer={answer} />)
    const section = screen.getByRole("region", { name: "Départ quand vous terminez une tâche" })
    const link = section.querySelector<HTMLAnchorElement>("[data-owner-done-task]")!
    expect([link.textContent, link.getAttribute("href"), section.querySelector("[data-owner-done-revision]")!.textContent]).toEqual([TASK, `#taches/${TASK}`, "2"])
    for (const words of ["Une seule exécution", "par le bouton Terminer ou en déplaçant sa carte", "Toute modification de la tâche avant cela rend la règle caduque",
      "la rouvrir ne la réarme pas", "l’occasion est perdue : elle n’est pas rattrapée", "pas de commande pour annuler", "ne donne aucun droit de la lire"]) {
      expect(section.textContent).toContain(words)
    }
    expect(screen.getByText("Droits demandés : aucun")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Activer after-task version 1" }))
    expect(answer).toHaveBeenCalledWith(expect.objectContaining({ id: "card-done" }), "approve")
  })

  it("keeps the exact MCP right check and the persona step check on this trigger", () => {
    const withTool = { ...definition, steps: [lookup, ...definition.steps] }
    expect(activatable(cardDefinitions(cardOf(withTool, ["mcp:fixture/lookup"])))).toBe(true)
    expect(activatable(cardDefinitions(cardOf(withTool)))).toBe(false)
    expect(activatable(cardDefinitions(cardOf({ ...definition, steps: [ask, ...definition.steps] })))).toBe(true)
    expect(activatable(cardDefinitions(cardOf({ ...definition, steps: [{ ...ask, agent: { ...ask.agent, tools: ["curl"] } }] })))).toBe(false)
  })

  it("never activates a task subscription it cannot read", () => {
    const card = cardOf({ ...definition, subscribe: [{ event: "kanban.owner_done@1", task_id: TASK }] })
    expect(activatable(cardDefinitions(card))).toBe(false)
    render(<CardView card={card} onAnswer={async () => {}} />)
    expect(document.querySelector('[data-owner-done-check="unreadable"]')).toBeTruthy()
    expect(screen.queryByRole("button", { name: /^Activer/ })).toBeNull()
  })

  it("says what will start the approved workflow instead of « aucune exécution automatique »", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(cardOf(definition, [], "approved"))))
    const outcome = await answerAndDescribe(cardOf(definition), "approve", () => {})
    expect(outcome).toEqual({ text: `« after-task » version 1 est activé : il tournera une fois, quand vous terminerez la tâche ${TASK} (révision 2).`, bad: false, workflow: "after-task" })
  })
})

describe("a workflow started when the owner finishes a task, after activation", () => {
  it("reads the engine's owner_done state from the workflow list", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json({ items: [{ ...item(undefined), owner_done: { task_id: TASK, revision: 2, state: "started", run_id: "r1", run_state: "queued" } }], watermark: 0 })))
    const [one] = await listWorkflows()
    expect(one.owner_done).toEqual({ task_id: TASK, revision: 2, state: "started", run_id: "r1", run_state: "queued" })
  })

  it("says a pending workflow waits, and that finishing the task while it is disabled loses the start", () => {
    render(<OwnerDoneStatus workflow={item({ task_id: TASK, revision: 2, state: "pending" }, "disabled")} show={() => {}} />)
    const line = document.querySelector<HTMLElement>('[data-owner-done-state="pending"]')!
    expect(line.querySelector("[data-owner-done-task]")!.getAttribute("href")).toBe(`#taches/${TASK}`)
    expect(line.textContent).toContain("l’occasion sera perdue")
  })

  it("says a stale workflow will never start, even if the task is reopened", () => {
    render(<OwnerDoneStatus workflow={item({ task_id: TASK, revision: 2, state: "stale" })} show={() => {}} />)
    expect(document.querySelector('[data-owner-done-state="stale"]')!.textContent).toContain("Il ne partira plus, même si vous la rouvrez")
    expect(document.querySelector('[data-action="owner-done-run"]')).toBeNull()
  })

  it("links a started workflow to its one run", () => {
    const show = vi.fn()
    render(<OwnerDoneStatus workflow={item({ task_id: TASK, revision: 2, state: "started", run_id: "r1", run_state: "succeeded" })} show={show} />)
    const line = document.querySelector<HTMLElement>('[data-owner-done-state="started"]')!
    expect(line.textContent).toContain("Réussie")
    fireEvent.click(line.querySelector('[data-action="owner-done-run"]')!)
    expect(show).toHaveBeenCalledWith("r1")
  })

  it("describes the trigger node as the owner's completion of one task", () => {
    const trigger: GraphNode = { id: "event", kind: "trigger", label: `kanban.owner_done@1 : une fois, quand vous terminez la tâche ${TASK} (révision 2)` }
    expect(nodeDescription(trigger, undefined)).toBe("Tâche : une seule exécution quand vous la terminez")
    const run = { id: "r", workflow_id: "after-task", definition_version: 1, state: "succeeded", event_kind: "kanban.owner_done@1", path: [], truncated: false, outputs: [], effects: [] }
    expect(nodeRunStatus(trigger, { reached: new Set(["event"]), wires: new Set(), stopped: undefined, branches: new Map() }, run)).toBe("Tâche terminée par vous")
  })
})

// The open detail follows the completion through the same 30 s re-read as a clock workflow, and
// stops once the workflow is stale.
describe("an open workflow waiting for a task while the app re-renders it", () => {
  let wake: object = { task_id: TASK, revision: 2, state: "pending" }
  const reads: string[] = []
  const base = { ...item(undefined), persona: "coordinator", definition_hash: "a".repeat(64), outputs: [],
    graph: { nodes: [{ id: "event", kind: "trigger", label: "kanban.owner_done@1" }, { id: "wake", kind: "output", label: "hour" }], edges: [{ from: "event", to: "wake" }] } }
  const signedOut = () => {}
  beforeEach(() => {
    vi.useFakeTimers()
    reads.length = 0
    window.location.hash = "#workflows/after-task"
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
      const path = String(input)
      reads.push(path)
      if (path.startsWith("/api/v1/workflows?")) return json({ items: [{ ...base, owner_done: wake }], watermark: 0 })
      if (path === "/api/v1/workflows/after-task") return json({ ...base, owner_done: wake })
      if (path === "/api/v1/workflows/after-task/definition") return json({ definition, persona: "coordinator", version: 1 })
      if (path.startsWith("/api/v1/runs?")) return json({ items: [], watermark: 0 })
      return new Response(null, { status: 404 })
    }))
  })
  const flush = () => act(async () => { await vi.advanceTimersByTimeAsync(0) })
  const state = () => document.querySelector(".wf-head [data-owner-done-state]")?.getAttribute("data-owner-done-state")

  it("shows the start after the owner finishes the task, without a reload", async () => {
    wake = { task_id: TASK, revision: 2, state: "pending" }
    const view = render(<EngineWorkflows onSignedOut={signedOut} cards={[]} />)
    await flush()
    expect(state()).toBe("pending")
    wake = { task_id: TASK, revision: 2, state: "started", run_id: "r1", run_state: "succeeded" }
    for (let s = 0; s < 40; s += 10) {
      await act(async () => { await vi.advanceTimersByTimeAsync(10_000) })
      view.rerender(<EngineWorkflows onSignedOut={signedOut} cards={[] as EngineCard[]} />)
      await flush()
    }
    expect(state()).toBe("started")
  })

  it("stops re-reading a stale workflow", async () => {
    wake = { task_id: TASK, revision: 2, state: "stale" }
    render(<EngineWorkflows onSignedOut={signedOut} cards={[]} />)
    await flush()
    expect(state()).toBe("stale")
    const before = reads.length
    await act(async () => { await vi.advanceTimersByTimeAsync(95_000) })
    expect(reads.length).toBe(before)
  })
})
