// @vitest-environment jsdom
import { createRef } from "react"
import { cleanup, render } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { RunDetail, WorkflowDetail } from "./api"
import { nodeRunStatus, WorkflowCanvas } from "./workflow-canvas"
import { CARD_WIDTH, definitionPlaces, definitionSteps, layoutGraph, runTrace, type WorkflowGraph } from "./workflow-graph"

// The owner-note triage the Coordinator proposes: an `if` with a task then an output on `then`,
// an output on `else`, and a common output after both.
const definition = {
  lang: 1, kind: "workflow", id: "tri-notes", persona: "coordinator", mode: "parallel", sensitivity: "private", inputs: [],
  subscribe: [{ event: "owner.note@1" }], limits: { allowance_s: 60 },
  outputs: { matched: { type: "boolean" }, reference: { type: "string" } },
  steps: [
    { id: "triage", if: "event.payload.text == 'urgent'", then: [
      { id: "urgent_task", task: { create: { assignee: "owner", title: "event.payload.text", category: "notes", data: { reference: "event.payload.reference" } } } },
      { id: "mark_urgent", output: { matched: "True" } },
    ], else: [{ id: "mark_routine", output: { matched: "False" } }] },
    { id: "done", output: { reference: "event.payload.reference" } },
  ],
}
// GET /api/v1/workflows/tri-notes draws it this way (assistant-engine workflows::graph): arms in
// then/else order, each arm's end joining the next step.
const graph: WorkflowGraph = {
  nodes: [
    { id: "event", kind: "trigger", label: "owner.note@1" },
    { id: "triage", kind: "if", label: "si event.payload.text == 'urgent'" },
    { id: "urgent_task", kind: "task", label: "tâche « event.payload.text » (notes)" },
    { id: "mark_urgent", kind: "output", label: "matched = True" },
    { id: "mark_routine", kind: "output", label: "matched = False" },
    { id: "done", kind: "output", label: "reference = event.payload.reference" },
  ],
  edges: [
    { from: "event", to: "triage" },
    { from: "triage", to: "urgent_task", label: "then" },
    { from: "urgent_task", to: "mark_urgent" },
    { from: "triage", to: "mark_routine", label: "else" },
    { from: "mark_urgent", to: "done" },
    { from: "mark_routine", to: "done" },
  ],
}
const workflow: WorkflowDetail = {
  id: "tri-notes", state: "enabled", mode: "parallel", active_version: 1, subscriptions: [{ kind: "owner.note", version: 1 }],
  failure_streak: 0, outputs: [], graph,
}
const runOf = (state: string, path: string[]): RunDetail => ({
  id: "run", workflow_id: "tri-notes", definition_version: 1, state, event_kind: "owner.note@1",
  path: path.map((node_id) => ({ node_id, iteration: 0 })), truncated: false, outputs: [], effects: [],
})
const steps = definitionSteps(definition)

function draw(run?: RunDetail) {
  const trace = runTrace(graph, workflow, run)
  return render(<WorkflowCanvas id="tri-notes" graph={graph} steps={steps} selected={null} onSelect={() => {}} zoom={1} trace={trace} run={run}
    layout={layoutGraph(graph, steps)} positions={new Map()} move={() => {}} viewport={createRef()} movable />)
}
const card = (id: string) => document.querySelector<HTMLElement>(`[data-node-id="${id}"]`)!
const ports = (id: string) => [...card(id).querySelectorAll<HTMLElement>(".wf-port")].map((port) => [port.dataset.portLabel, port.textContent, port.dataset.route])

afterEach(cleanup)

describe("a condition step on the workflow canvas", () => {
  it("reads nested branch steps and lays both arms out without overlap before the common step", () => {
    expect(steps.get("mark_routine")?.output).toEqual({ matched: "False" })
    expect(definitionPlaces(definition).get("mark_urgent")).toEqual({ within: [{ step: "triage", branch: "then" }], after: undefined })
    expect(definitionPlaces(definition).get("done")).toEqual({ within: [], after: "triage" })
    const { nodes, wires } = layoutGraph(graph, steps)
    for (const a of nodes) for (const b of nodes) {
      if (a === b) continue
      const apart = a.x + CARD_WIDTH <= b.x || b.x + CARD_WIDTH <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y
      expect(apart, `${a.id} overlaps ${b.id}`).toBe(true)
    }
    const at = (id: string) => nodes.find((node) => node.id === id)!
    expect(at("urgent_task").x).toBe(at("mark_routine").x)
    expect(at("urgent_task").y).toBeLessThan(at("mark_routine").y)
    expect(at("done").x).toBeGreaterThan(at("mark_urgent").x)
    expect(wires.map(({ edge }) => [edge.from, edge.to, edge.label])).toEqual(expect.arrayContaining([["triage", "urgent_task", "then"], ["triage", "mark_routine", "else"]]))
  })

  it("names both branches in French and leaves them untaken without a run", () => {
    draw()
    expect(card("triage").textContent).toContain("Condition")
    expect(card("triage").textContent).toContain("si event.payload.text == 'urgent'")
    expect(ports("triage")).toEqual([["then", "si vrai", undefined], ["else", "sinon", undefined]])
  })

  it("shows the branch a run took and leaves the other path untaken", () => {
    const run = runOf("succeeded", ["triage", "mark_routine", "done"])
    draw(run)
    expect(ports("triage")).toEqual([["then", "si vrai", "skipped"], ["else", "sinon", "taken"]])
    expect(card("triage").getAttribute("aria-label")).toBe("Condition : triage. Branche prise : sinon")
    expect(card("urgent_task").dataset.trace).toBe("off")
    expect(card("mark_urgent").dataset.trace).toBe("off")
    expect(card("done").dataset.trace).toBe("reached")
    const taken = [...document.querySelectorAll<SVGPathElement>('path[data-trace="taken"]')].map((p) => `${p.dataset.edgeFrom}>${p.dataset.edgeTo}`)
    expect(taken).toEqual(["event>triage", "triage>mark_routine", "mark_routine>done"])
  })

  it("keeps a condition that failed as a failure, with no branch taken", () => {
    const run = runOf("failed", [])
    draw(run)
    expect(card("triage").dataset.trace).toBe("stopped")
    expect(nodeRunStatus(graph.nodes[1], runTrace(graph, workflow, run), run)).toBe("Échec à cette étape : aucune branche prise")
    expect(ports("triage").map(([, , route]) => route)).toEqual([undefined, undefined])
    expect(document.querySelectorAll('path[data-trace="taken"]')).toHaveLength(0)
    expect(["urgent_task", "mark_routine", "done"].map((id) => card(id).dataset.trace)).toEqual(["off", "off", "off"])
  })

  it("does not guess where a run failed after the condition chose a branch it did not record", () => {
    const run = runOf("failed", ["triage"])
    const trace = runTrace(graph, workflow, run)!
    expect(trace.stopped).toBeUndefined()
    expect(nodeRunStatus(graph.nodes[1], trace, run)).toBe("Branche non visible dans le chemin enregistré")
  })
})
