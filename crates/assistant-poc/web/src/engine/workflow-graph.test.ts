import { describe, expect, it } from "vitest"
import type { RunDetail, WorkflowDetail } from "./api"
import { CARD_WIDTH, branchWords, cardPosition, definitionPlaces, definitionSteps, layoutGraph, portsOf, runTrace, recordedDecision, decisionUsageWords, type WorkflowGraph } from "./workflow-graph"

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
  it("keeps loop body steps nested and indented in definition navigation", () => {
    const steps = definitionSteps({ steps: [{ id: "each", loop: { over: "items", max: 3, as: "item", do: [
      { id: "create", task: { create: { title: "item" } } },
    ] } }] })
    expect(steps.get("create")?.task).toBeDefined()
    expect(layoutGraph({ nodes: [{ id: "each", kind: "loop", label: "repeat" }, { id: "create", kind: "task", label: "create" }], edges: [{ from: "each", to: "create", label: "each" }] }, steps).nodes.map((node) => node.id)).toEqual(["each", "create"])
  })
  it("reads a find_tasks step's three arms, labels them in French and rejoins the next step", () => {
    const definition = { steps: [
      { id: "match", find_tasks: {
        category: "'attentes'",
        none: [{ id: "n1", output: {} }, { id: "n2", output: {} }],
        one: [{ id: "o1", output: {} }],
        several: [{ id: "s1", output: {} }, { id: "s2", output: {} }],
      } },
      { id: "after", output: {} },
    ] }
    const steps = definitionSteps(definition)
    expect(steps.get("o1")?.output).toEqual({})
    const places = definitionPlaces(definition)
    expect(places.get("n2")).toEqual({ within: [{ step: "match", branch: "none" }], after: undefined })
    expect(places.get("o1")).toEqual({ within: [{ step: "match", branch: "one" }], after: undefined })
    expect(places.get("s2")).toEqual({ within: [{ step: "match", branch: "several" }], after: undefined })
    expect(places.get("after")).toEqual({ within: [], after: "match" })
    const found: WorkflowGraph = {
      nodes: ["match", "n1", "n2", "o1", "s1", "s2", "after"].map((id) => ({
        id, kind: id === "match" ? "find_tasks" : "output", label: id,
      })),
      edges: [
        { from: "match", to: "n1", label: "none" }, { from: "n1", to: "n2" },
        { from: "match", to: "o1", label: "one" },
        { from: "match", to: "s1", label: "several" }, { from: "s1", to: "s2" },
        { from: "n2", to: "after" }, { from: "o1", to: "after" }, { from: "s2", to: "after" },
      ],
    }
    const ports = portsOf(found.nodes[0], found.edges, steps.get("match"))
    expect(ports.map(({ label, to }) => [branchWords("find_tasks", label), to]))
      .toEqual([["aucune", "n1"], ["une seule", "o1"], ["plusieurs", "s1"]])
    for (const last of ["n2", "o1", "s2"]) {
      expect(found.edges).toContainEqual({ from: last, to: "after" })
    }
  })

  it("routes branches to their real targets and keeps a join after a branching step", () => {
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
  it.each(["yes", "no", "unsure"])("uses the recorded decide branch %s even when branch edges converge", (decision) => {
    const converged: WorkflowGraph = { nodes: [{ id: "choice", kind: "decide", label: "choice" }, { id: "join", kind: "output", label: "join" }],
      edges: ["yes", "no", "unsure"].map((label) => ({ from: "choice", to: "join", label })) }
    const workflow: WorkflowDetail = { ...w, graph: converged }
    const trace = runTrace(converged, workflow, { ...run, path: [{ node_id: "choice", iteration: 0, decision }] })!
    expect(trace.branches.get("choice")).toBe(decision)
  })
  it("keeps nested decisions independent, including identical branch names", () => {
    const nested: WorkflowGraph = { nodes: [{ id: "outer", kind: "decide", label: "outer" }, { id: "inner", kind: "decide", label: "inner" }, { id: "join", kind: "output", label: "join" }],
      edges: [{ from: "outer", to: "inner", label: "yes" }, { from: "inner", to: "join", label: "yes" }, { from: "inner", to: "join", label: "no" }] }
    const workflow: WorkflowDetail = { ...w, graph: nested }
    const trace = runTrace(nested, workflow, { ...run, path: [{ node_id: "outer", iteration: 0, decision: "yes" }, { node_id: "inner", iteration: 0, decision: "no" }] })!
    expect([...trace.branches]).toEqual([["outer", "yes"], ["inner", "no"]])
  })
  it("does not infer an absent decision from ambiguous convergence or failed history", () => {
    const converged: WorkflowGraph = { nodes: [{ id: "choice", kind: "decide", label: "choice" }, { id: "join", kind: "output", label: "join" }],
      edges: ["yes", "no", "unsure"].map((label) => ({ from: "choice", to: "join", label })) }
    const workflow: WorkflowDetail = { ...w, graph: converged }
    const trace = runTrace(converged, workflow, { ...run, path: [{ node_id: "choice", iteration: 0 }, { node_id: "join", iteration: 0 }] })!
    expect(trace.branches.has("choice")).toBe(false)
    expect(runTrace(converged, workflow, { ...run, state: "failed", path: [{ node_id: "choice", iteration: 0 }] })?.branches.has("choice")).toBe(false)
    expect(recordedDecision({ ...run, state: "failed", path: [{ node_id: "choice", iteration: 0 }] }, "choice", { yes: [], no: [], unsure: [] })).toBeUndefined()
  })
  it.each([
    ["input known, output absent", { input_tokens: 9 }, "Entrée : 9 jetons · Sortie : inconnu"],
    ["output known only", { output_tokens: 4 }, "Entrée : inconnu · Sortie : 4 jetons"],
    ["both unknown", { input_tokens: 0, output_tokens: 0 }, "Entrée : inconnu · Sortie : inconnu"],
    ["both known", { input_tokens: 9, output_tokens: 4 }, "Entrée : 9 jetons · Sortie : 4 jetons"],
    ["null and missing", { input_tokens: null, output_tokens: undefined }, "Entrée : inconnu · Sortie : inconnu"],
  ])("describes usage independently for %s", (_, usage, expected) => {
    expect(decisionUsageWords({ ...run, path: [{ node_id: "choice", iteration: 0, usage } as RunDetail["path"][number]] }, "choice")).toBe(expected)
  })
  it("retains iteration indexes in repeated loop checkpoints", () => {
    const loopGraph: WorkflowGraph = { nodes: [{ id: "each", kind: "loop", label: "repeat" }, { id: "created", kind: "task", label: "create" }], edges: [{ from: "each", to: "created", label: "each" }] }
    const workflow: WorkflowDetail = { ...w, graph: loopGraph }
    const trace = runTrace(loopGraph, workflow, { ...run, path: [{ node_id: "each", iteration: 0 }, { node_id: "created", iteration: 0 }, { node_id: "created", iteration: 1 }] })!
    expect([...trace.reached]).toEqual(["each", "created"])
    expect(trace.wires).toContain(loopGraph.edges[0])
  })
})
