// @vitest-environment jsdom
import { createRef } from "react"
import { cleanup, render } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { RunDetail, WorkflowDetail } from "./api"
import { nodeRunStatus, WorkflowCanvas } from "./workflow-canvas"
import { branchInto, CARD_WIDTH, definitionPlaces, definitionSteps, layoutGraph, runTrace, takenBranch, type WorkflowGraph } from "./workflow-graph"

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
const proposal = (id: string) => document.querySelector<HTMLElement>(`[data-node-id="${id}"]`)!
const ports = (id: string) => [...proposal(id).querySelectorAll<HTMLElement>(".wf-port")].map((port) => [port.dataset.portLabel, port.textContent, port.dataset.route])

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
    expect(proposal("triage").textContent).toContain("Condition")
    expect(proposal("triage").textContent).toContain("si event.payload.text == 'urgent'")
    expect(ports("triage")).toEqual([["then", "si vrai", undefined], ["else", "sinon", undefined]])
  })

  it("shows the branch a run took and leaves the other path untaken", () => {
    const run = runOf("succeeded", ["triage", "mark_routine", "done"])
    draw(run)
    expect(ports("triage")).toEqual([["then", "si vrai", "skipped"], ["else", "sinon", "taken"]])
    expect(proposal("triage").getAttribute("aria-label")).toBe("Condition : triage. Branche prise : sinon")
    expect(proposal("urgent_task").dataset.trace).toBe("off")
    expect(proposal("mark_urgent").dataset.trace).toBe("off")
    expect(proposal("done").dataset.trace).toBe("reached")
    const taken = [...document.querySelectorAll<SVGPathElement>('path[data-trace="taken"]')].map((p) => `${p.dataset.edgeFrom}>${p.dataset.edgeTo}`)
    expect(taken).toEqual(["event>triage", "triage>mark_routine", "mark_routine>done"])
  })

  it("keeps a condition that failed as a failure, with no branch taken", () => {
    const run = runOf("failed", [])
    draw(run)
    expect(proposal("triage").dataset.trace).toBe("stopped")
    expect(nodeRunStatus(graph.nodes[1], runTrace(graph, workflow, run), run)).toBe("Échec à cette étape : aucune branche prise")
    expect(ports("triage").map(([, , route]) => route)).toEqual([undefined, undefined])
    expect(document.querySelectorAll('path[data-trace="taken"]')).toHaveLength(0)
    expect(["urgent_task", "mark_routine", "done"].map((id) => proposal(id).dataset.trace)).toEqual(["off", "off", "off"])
  })

  it("does not guess where a run failed after the condition chose a branch it did not record", () => {
    const run = runOf("failed", ["triage"])
    const trace = runTrace(graph, workflow, run)!
    expect(trace.stopped).toBeUndefined()
    expect(nodeRunStatus(graph.nodes[1], trace, run)).toBe("Branche non visible dans le chemin enregistré")
  })

  it("does not guess where a run failed after the condition chose a branch it did not record (unchanged)", () => {
    expect(takenBranch(runTrace(graph, workflow, runOf("failed", ["triage"])), "triage")).toBeUndefined()
  })
})

// The same condition with an empty `else`, as condition-check.py proposes it: alone (the branch is
// the last step) or followed by the common step `done`.
const triage = { ...definition.steps[0], then: definition.steps[0].then!.slice(0, 1), else: [] }
const endGraph: WorkflowGraph = { nodes: graph.nodes.slice(0, 3), edges: graph.edges.slice(0, 2) }
const endWorkflow: WorkflowDetail = { ...workflow, id: "empty-end", graph: endGraph }
const endSteps = definitionSteps({ steps: [triage] })
const endRun = (state: string, extra: Partial<RunDetail> = {}): RunDetail => ({ ...runOf(state, ["triage"]), workflow_id: "empty-end", ...extra })
const joinDefinition = { steps: [triage, definition.steps[1]] }
const joinGraph: WorkflowGraph = {
  nodes: [...graph.nodes.slice(0, 3), graph.nodes[5]],
  edges: [graph.edges[0], graph.edges[1], { from: "urgent_task", to: "done" }, { from: "triage", to: "done", label: "else" }],
}

describe("a condition with an empty else branch", () => {
  it("reads a succeeded run that ends at a last-step condition as having taken else", () => {
    const run = endRun("succeeded")
    const trace = runTrace(endGraph, endWorkflow, run)!
    expect(takenBranch(trace, "triage")).toBe("else")
    expect([...trace.wires].map((edge) => edge.to)).toEqual(["triage"])
    expect(nodeRunStatus(endGraph.nodes[1], trace, run)).toBe("Branche prise : sinon")
    render(<WorkflowCanvas id="empty-end" graph={endGraph} steps={endSteps} selected={null} onSelect={() => {}} zoom={1} trace={trace} run={run}
      layout={layoutGraph(endGraph, endSteps)} positions={new Map()} move={() => {}} viewport={createRef()} movable />)
    expect(ports("triage")).toEqual([["then", "si vrai", "skipped"], ["else", "sinon", "taken"]])
    expect(proposal("urgent_task").dataset.trace).toBe("off")
    expect(document.querySelectorAll('path[data-trace="taken"]')).toHaveLength(1)
  })

  it("does not read else from a run that failed, is unfinished, truncated or of another version", () => {
    for (const run of [endRun("failed"), endRun("running"), endRun("waiting"), endRun("succeeded", { truncated: true })]) {
      expect(takenBranch(runTrace(endGraph, endWorkflow, run), "triage"), run.state).toBeUndefined()
    }
    expect(runTrace(endGraph, endWorkflow, endRun("succeeded", { definition_version: 2 }))).toBeUndefined()
    // With a step after the condition, a run that stopped right after it has not shown its branch.
    expect(takenBranch(runTrace(joinGraph, { ...workflow, graph: joinGraph }, runOf("succeeded", ["triage"])), "triage")).toBeUndefined()
  })

  it("keeps the common step after an empty else out of that branch, also when nested", () => {
    const places = definitionPlaces(joinDefinition)
    expect(branchInto(places, "triage", "urgent_task", "then")).toBe(true)
    expect(branchInto(places, "triage", "done", "else")).toBe(false)
    const run = runOf("succeeded", ["triage", "done"])
    expect(takenBranch(runTrace(joinGraph, { ...workflow, graph: joinGraph }, run), "triage")).toBe("else")
    // outer › then holds an inner condition with an empty else, followed by `after_inner`.
    const nested = definitionPlaces({ steps: [{ id: "outer", if: "True", then: [
      { id: "inner", if: "False", then: [{ id: "a", output: { x: "True" } }], else: [] },
      { id: "after_inner", output: { y: "True" } },
    ], else: [] }, { id: "last", output: { z: "True" } }] })
    expect(branchInto(nested, "outer", "inner", "then")).toBe(true)
    expect(branchInto(nested, "inner", "a", "then")).toBe(true)
    expect(branchInto(nested, "inner", "after_inner", "else")).toBe(false)
    expect(branchInto(nested, "outer", "last", "else")).toBe(false)
    expect(nested.get("after_inner")).toEqual({ within: [{ step: "outer", branch: "then" }], after: "inner" })
  })
})
