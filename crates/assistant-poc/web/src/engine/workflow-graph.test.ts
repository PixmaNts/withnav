import { describe, expect, it } from "vitest"
import type { RunDetail, WorkflowDetail } from "./api"
import { CARD_WIDTH, cardPosition, definitionSteps, layoutGraph, runTrace, type WorkflowGraph } from "./workflow-graph"

const graph: WorkflowGraph = {
  nodes: [
    { id: "event", kind: "trigger", label: "test.event@1" },
    { id: "choice", kind: "decide", label: "choix" },
    { id: "write", kind: "output", label: "sortie" },
    { id: "end", kind: "output", label: "fin" },
  ],
  edges: [
    { from: "event", to: "choice" },
    { from: "choice", to: "write", label: "yes" },
    { from: "choice", to: "end", label: "no" },
    { from: "choice", to: "end", label: "unsure" },
    { from: "write", to: "end" },
  ],
}
const w: WorkflowDetail = { id: "test", active_version: 2, state: "enabled", mode: "parallel", subscriptions: [{ kind: "test.event", version: 1 }], failure_streak: 0, outputs: [], graph }
const run: RunDetail = {
  id: "r", workflow_id: "test", definition_version: 2, state: "succeeded", event_kind: "test.event@1",
  path: ["choice", "end"].map((node_id) => ({ node_id, iteration: 0 })), truncated: false, outputs: [], effects: [],
}

describe("workflow canvas graph", () => {
  it("follows displaced nodes at both wire ends and expands the canvas without changing graph topology", () => {
    const baseline = layoutGraph(graph, new Map())
    const moved = layoutGraph(graph, new Map(), new Map([["event", cardPosition({ x: 900, y: 600 })], ["choice", cardPosition({ x: -200, y: -100 })]]))
    const triggerWire = moved.wires.find(({ edge }) => edge.from === "event")!
    expect(triggerWire.edge).toBe(graph.edges[0])
    expect(triggerWire.d).toMatch(new RegExp(`^M ${900 + CARD_WIDTH} 723\\.5 .* 8 22$`))
    expect(moved.width).toBeGreaterThan(900 + CARD_WIDTH)
    expect(moved.height).toBeGreaterThan(600 + 135)
    expect(moved.wires.map(({ edge }) => edge)).toEqual(baseline.wires.map(({ edge }) => edge))
  })
  it("routes branches to their real targets and keeps a join after all predecessors", () => {
    const definition = { steps: [{ id: "choice", decide: { answers: { yes: [{ id: "write", output: { matched: "True" } }], no: [], unsure: [], stop: [] } } }] }
    const steps = definitionSteps(definition)
    expect(steps.get("write")?.output).toEqual({ matched: "True" })
    const { nodes, wires, height } = layoutGraph(graph, steps)
    const byId = (id: string) => nodes.find((node) => node.id === id)!
    expect(byId("end").x).toBeGreaterThan(byId("write").x)
    expect(byId("choice").ports.map(({ label, to }) => [label, to])).toEqual([["yes", "write"], ["no", "end"], ["unsure", "end"], ["stop", undefined]])
    expect(wires).toHaveLength(5)
    expect(wires.filter(({ edge }) => edge.from === "choice" && edge.to === "end").every(({ d }) => d.includes(" V "))).toBe(true)
    expect(height).toBeGreaterThan(byId("choice").y + byId("choice").height)
  })

  it("highlights observed checkpoints without guessing which equal-destination branch was taken", () => {
    const trace = runTrace(graph, w, run)!
    expect([...trace.reached]).toEqual(["choice", "end", "event"])
    expect([...trace.wires]).toEqual([graph.edges[0]])
    expect(runTrace(graph, w, { ...run, definition_version: 1 })).toBeUndefined()
    expect(runTrace(graph, w, { ...run, path: [] })?.reached).toEqual(new Set(["event"]))
    expect(runTrace(graph, w, { ...run, path: [], event_kind: undefined })?.reached.size).toBe(0)
  })
})
