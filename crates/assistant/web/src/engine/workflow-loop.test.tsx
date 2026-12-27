// @vitest-environment jsdom
import { createRef } from "react"
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { askSteps, type RunQuestion, type WorkflowDetail } from "./api"
import { parseDefinition } from "./definition"
import { ProposedDefinition } from "./proposed-definition"
import { LOOP_LIMITS, loopLimits } from "./loop-words"
import { WorkflowCanvas } from "./workflow-canvas"
import { definitionPlaces, definitionSteps, layoutGraph, type WorkflowGraph } from "./workflow-graph"
import { EngineWorkflows } from "./workflows"
import type { Offered } from "./definition"

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } })
const settle = () => act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)) })

const lookup = { id: "lookup", tool: { server: "fixture", name: "lookup", arguments: { value: "item" }, result: { matched: { type: "boolean" } } } }
const shape = { id: "shape", transform: { program: "{'n': 1}", arguments: { value: "item" }, result: { n: { type: "integer" } } } }
const pick = { id: "pick", model: "provider/model", decide: { question: "Garder ?", answers: { yes: [], no: [], unsure: [] } } }
const question = { id: "question", ask: { context: "item", options: ["garder", "ignorer"], on_answer: { garder: [], ignorer: [] }, on_refused: [] } }
const task = { id: "made", task: { create: { assignee: "owner", title: "item", category: "notes", data: {} } } }

const proposalWith = (definition: object, added: string[] = []): RunQuestion & Offered => ({
  id: "proposal-loop", state: "pending", subject: { kind: "change" },
  request: { target: { kind: "workflow", id: "loop-flow" }, base_hash: null, proposed_hash: "a".repeat(64), rights_delta: { added, removed: [] } },
  options: ["approve"], binding: "b".repeat(64), created_at: "2026-12-12T19:00:00Z", expires_at: "2099-12-12T20:00:00Z",
  change: { target_kind: "workflow", target_id: "loop-flow", version: 1, proposed_hash: "a".repeat(64), rights_delta: { added, removed: [] },
    affected_readers: [], sentence: "Pour chaque élément : appelle l’outil fixture/lookup.", definition: JSON.stringify(definition) },
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  window.location.hash = ""
})

describe("the loop limits sentence", () => {
  it("says the body runs once per element and direct results are ordered lists, not the old task-only claim", () => {
    const text = loopLimits([task], 20)
    expect(LOOP_LIMITS).toContain("une fois par élément")
    expect(LOOP_LIMITS).toContain("étapes directes du corps")
    expect(LOOP_LIMITS).toContain("listes ordonnées")
    expect(text).not.toContain("Chaque étape de création de tâche dans le corps crée une tâche")
    expect(text).toContain("Par élément : 1 tâche créée.")
    expect(text).toContain("Au plus 20 éléments, donc au plus 20 tâches créées.")
  })

  it("counts each kind at any depth, names tool and decide as external or billable, and asks as waiting proposals", () => {
    const toolAndIf = loopLimits([
      lookup,
      { id: "check", if: "lookup.matched", then: [], else: [] },
    ], 2)
    expect(toolAndIf).toContain("1 appel d’outil MCP (action externe)")
    expect(toolAndIf).toContain("1 condition")
    expect(toolAndIf).toContain("Au plus 2 éléments, donc au plus 2 appels d’outil et 2 conditions.")

    const decideAndAsk = loopLimits([pick, question], 5)
    expect(decideAndAsk).toContain("1 décision par modèle (facturable)")
    expect(decideAndAsk).toContain("1 question pour vous")
    expect(decideAndAsk).toContain("attend votre réponse")
    expect(decideAndAsk).toContain("une question")
    expect(decideAndAsk).toContain("dans l’ordre")
    expect(decideAndAsk).toContain("Au plus 5 éléments, donc au plus 5 décisions et 5 questions")

    const nested = loopLimits([
      { id: "gate", if: "True", then: [task, { ...task, id: "second" }], else: [] },
    ], 3)
    expect(nested).toContain("2 tâches créées")
    expect(nested).toContain("Au plus 3 éléments, donc au plus 3 conditions et 6 tâches créées.")

    const allTasks = loopLimits([
      { id: "create", task: { create: {} } },
      { id: "find", task: { find: { category: "'c'" } } },
      { id: "update", task: { update: "find.task_id", state: "'done'", revision: "find.revision" } },
    ], 4)
    expect(allTasks).toContain("1 tâche créée")
    expect(allTasks).toContain("1 recherche de tâche")
    expect(allTasks).toContain("1 mise à jour de tâche")
  })
})

describe("the approval proposal loop section", () => {
  it("finds a loop nested inside an if branch and shows the per-kind sentence", () => {
    const definition = {
      lang: 1, kind: "workflow", id: "loop-flow", persona: "budget", mode: "parallel", sensitivity: "private", inputs: [],
      subscribe: [{ event: "owner.note@1" }], limits: { allowance_s: 600 }, outputs: {},
      steps: [{ id: "gate", if: "True", then: [
        { id: "each", loop: { over: "event.payload.items", max: 4, as: "item", do: [lookup, { id: "check", if: "lookup.matched", then: [], else: [] }] } },
      ], else: [] }],
    }
    render(<ProposedDefinition offered={proposalWith(definition, ["mcp:fixture/lookup"])} answer={async () => {}} />)
    const section = document.querySelector<HTMLElement>('[data-section="proposal-loop"]')!
    expect(section).toBeTruthy()
    expect(section.textContent).toContain("each")
    expect(section.textContent).toContain("event.payload.items")
    expect(section.textContent).toContain("4 éléments")
    expect(section.textContent).toContain("2 étapes")
    expect(section.textContent).toContain("1 appel d’outil MCP (action externe)")
    expect(section.textContent).toContain("1 condition")
    expect(section.textContent).toContain("Au plus 4 éléments, donc au plus 4 appels d’outil et 4 conditions.")
  })

  it("keeps its unreadable refusals for an ambiguous or malformed loop", () => {
    const twoLoops = {
      steps: [
        { id: "one", loop: { over: "items", max: 2, as: "a", do: [task] } },
        { id: "two", loop: { over: "items", max: 2, as: "b", do: [task] } },
      ],
    }
    render(<ProposedDefinition offered={proposalWith(twoLoops)} answer={async () => {}} />)
    expect(document.querySelector('[data-loop-check="unreadable"]')?.textContent).toContain("Boucle illisible")
    cleanup()
    const malformed = { steps: [{ id: "each", loop: { over: "items", max: "2", as: "item", do: [task] } }] }
    render(<ProposedDefinition offered={proposalWith(malformed)} answer={async () => {}} />)
    expect(document.querySelector('[data-loop-check="unreadable"]')).toBeTruthy()
    expect(screen.queryByRole("region", { name: "Boucle sur une liste" })).toBeNull()
  })

  it("shows a tool, a decide, a transform and an ask in their own sections when they sit in a loop body", () => {
    const definition = {
      lang: 1, kind: "workflow", id: "loop-flow", persona: "budget", mode: "parallel", sensitivity: "private", inputs: [],
      subscribe: [{ event: "owner.note@1" }], limits: { allowance_s: 600 }, outputs: {},
      steps: [{ id: "each", loop: { over: "event.payload.items", max: 3, as: "item", do: [lookup, pick, shape, question] } }],
    }
    const proposal = proposalWith(definition, ["mcp:fixture/lookup"])
    expect(askSteps(parseDefinition(JSON.stringify(definition)))?.asks.map((ask) => ask.step)).toEqual(["question"])
    render(<ProposedDefinition offered={proposal} answer={async () => {}} />)
    expect(document.querySelector('[data-section="proposal-mcp-calls"] [data-mcp-call="mcp:fixture/lookup"]')).toBeTruthy()
    expect(document.querySelector('[data-section="proposal-decision"] [data-decision-step="pick"]')).toBeTruthy()
    expect(document.querySelector('[data-section="proposal-transform-steps"] [data-transform-step="shape"]')).toBeTruthy()
    const ask = document.querySelector<HTMLElement>('[data-section="proposal-ask-steps"] [data-ask-step="question"]')
    expect(ask).toBeTruthy()
    expect(ask!.textContent).toContain("garder")
    expect(ask!.textContent).toContain("ignorer")
    expect(ask!.textContent).toContain("item")
    expect(screen.getByRole("button", { name: "Activer loop-flow version 1" })).toBeTruthy()
  })

  it("says before he activates whether the workflow sends its questions to Telegram", () => {
    const definition = {
      lang: 1, kind: "workflow", id: "loop-flow", persona: "budget", mode: "parallel", sensitivity: "private", inputs: [],
      subscribe: [{ event: "owner.note@1" }], limits: { allowance_s: 600 }, outputs: {}, steps: [question],
    }
    render(<ProposedDefinition offered={proposalWith(definition)} answer={async () => {}} />)
    expect(document.querySelector("[data-ask-telegram]")!.textContent).toBe("Ses questions attendent dans Aujourd’hui : rien ne vous est envoyé sur Telegram.")
    cleanup()
    render(<ProposedDefinition offered={proposalWith({ ...definition, ask_on_telegram: true })} answer={async () => {}} />)
    const said = document.querySelector("[data-ask-telegram]")!
    expect(said.textContent).toBe("Ses questions vous sont aussi envoyées sur Telegram.")
    expect(said.closest("details")).toBeNull()
  })
})

const mixedLoopDefinition = {
  lang: 1, kind: "workflow", id: "loop-flow", persona: "budget", mode: "parallel", sensitivity: "private", inputs: [],
  subscribe: [{ event: "owner.note@1" }], limits: { allowance_s: 600 }, outputs: {},
  steps: [{ id: "each", loop: { over: "event.payload.items", max: 5, as: "item", do: [
    lookup, shape, pick, question,
    { id: "check", if: "lookup.matched", then: [task], else: [] },
  ] } }],
}
const loopGraph: WorkflowGraph = {
  nodes: [
    { id: "event", kind: "trigger", label: "owner.note@1" },
    { id: "each", kind: "loop", label: "Boucle" },
    { id: "lookup", kind: "tool", label: "lookup" },
    { id: "shape", kind: "transform", label: "shape" },
    { id: "pick", kind: "decide", label: "pick" },
    { id: "question", kind: "ask", label: "question" },
    { id: "check", kind: "if", label: "check" },
    { id: "made", kind: "task", label: "made" },
  ],
  edges: [
    { from: "event", to: "each" },
    { from: "each", to: "lookup", label: "each" },
    { from: "lookup", to: "shape" },
    { from: "shape", to: "pick" },
    { from: "pick", to: "question" },
    { from: "question", to: "check" },
    { from: "check", to: "made", label: "then" },
  ],
}

describe("the graph and the inspector of a loop body", () => {
  it("draws body steps of every kind inside the loop and a branch step in its branch", () => {
    const steps = definitionSteps(mixedLoopDefinition)
    expect([...steps.keys()]).toEqual(["each", "lookup", "shape", "pick", "question", "check", "made"])
    const places = definitionPlaces(mixedLoopDefinition)
    expect(places.get("lookup")).toEqual({ within: [{ step: "each", branch: "each" }], after: undefined })
    expect(places.get("made")).toEqual({ within: [{ step: "each", branch: "each" }, { step: "check", branch: "then" }], after: undefined })
    render(<WorkflowCanvas id="loop-flow" graph={loopGraph} steps={steps} selected={null} onSelect={() => {}} zoom={1} trace={undefined}
      layout={layoutGraph(loopGraph, steps)} positions={new Map()} move={() => {}} viewport={createRef()} movable />)
    for (const [id, kind] of [["lookup", "tool"], ["shape", "transform"], ["pick", "decide"], ["question", "ask"], ["check", "if"], ["made", "task"]] as const) {
      const proposal = document.querySelector<HTMLElement>(`[data-node-id="${id}"]`)
      expect(proposal?.dataset.nodeKind, id).toBe(kind)
    }
  })

  it("shows the same per-kind limits sentence in the workflow inspector's loop settings", async () => {
    window.location.hash = "#workflows/loop-flow"
    const detail: WorkflowDetail = {
      id: "loop-flow", state: "enabled", mode: "parallel", persona: "budget", active_version: 1,
      subscriptions: [{ kind: "owner.note", version: 1 }], failure_streak: 0, outputs: [], graph: loopGraph,
    }
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
      const path = String(input)
      if (path.startsWith("/api/v1/workflows?")) return json({ items: [detail], watermark: 0 })
      if (path === "/api/v1/workflows/loop-flow") return json(detail)
      if (path === "/api/v1/workflows/loop-flow/definition") return json({ definition: mixedLoopDefinition, persona: "budget", version: 1 })
      if (path.startsWith("/api/v1/runs?")) return json({ items: [], watermark: 0 })
      if (path === "/api/v1/sources/webhook") return json({ status: "unprovisioned", configured: false, listener_eligible: false, accepting: false })
      return new Response(null, { status: 404 })
    }))
    render(<EngineWorkflows onSignedOut={() => {}} proposals={[]} />)
    await settle()
    await waitFor(() => expect(document.querySelector('[data-step-id="each"]')).toBeTruthy())
    fireEvent.click(screen.getByRole("tab", { name: "Étapes" }))
    fireEvent.click(document.querySelector('[data-step-id="each"]')!)
    await settle()
    const settings = document.querySelector<HTMLElement>('[data-section="loop-settings"]')!
    expect(settings).toBeTruthy()
    expect(settings.textContent).toContain("event.payload.items")
    expect(settings.textContent).toContain("5 éléments")
    expect(settings.textContent).toContain("5 étapes")
    expect(settings.textContent).toContain(loopLimits(mixedLoopDefinition.steps[0].loop.do, 5))
    for (const words of ["1 appel d’outil MCP (action externe)", "1 transformation de données", "1 décision par modèle (facturable)", "1 question pour vous", "1 condition"]) {
      expect(settings.textContent).toContain(words)
    }
  })
})
