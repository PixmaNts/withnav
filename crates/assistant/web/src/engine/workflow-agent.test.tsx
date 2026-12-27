// @vitest-environment jsdom
import { createRef } from "react"
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { activatable, agentAsk, agentAsks, type RunQuestion, type RunDetail, type WorkflowDetail } from "./api"
import { readDefinitions, parseDefinition } from "./definition"
import { AgentAskFacts, ProposedDefinition } from "./proposed-definition"
import { nodeRunStatus, WorkflowCanvas } from "./workflow-canvas"
import { definitionSteps, layoutGraph, runTrace, takenBranch, type WorkflowGraph } from "./workflow-graph"
import type { Offered } from "./definition"

// night-runs/persona-note.json, the definition the real-host run approves, plus a second persona
// step nested in the condition's then branch.
const classify = { id: "classify", agent: {
  goal: "GOAL-CLASSIFY: classify the supplied text. Reply priority or routine.",
  arguments: { text: "event.payload.text" }, tools: [], max_turns: 1, max_output_tokens: 64, timeout_s: 15,
} }
const explain = { id: "explain", agent: { goal: "Explain why in one sentence.", arguments: { text: "event.payload.text", label: "classify.answer" }, tools: [], max_turns: 1, max_output_tokens: 128, timeout_s: 20 } }
const definition = {
  lang: 1, kind: "workflow", id: "persona-note", persona: "shopper", mode: "parallel", sensitivity: "private", inputs: [],
  subscribe: [{ event: "owner.note@1" }], limits: { allowance_s: 60 },
  outputs: { matched: { type: "boolean" }, answer: { type: "string" } },
  steps: [
    classify,
    { id: "check", if: "classify.answer == 'priority'", then: [explain, { id: "yes", output: { matched: "True" } }], else: [{ id: "no", output: { matched: "False" } }] },
    { id: "result", output: { answer: "classify.answer" } },
  ],
}
const lookup = { id: "lookup", tool: { server: "fixture", name: "lookup", arguments: { value: "event.payload.reference" }, result: { matched: { type: "boolean" } } } }
const runQuestionOf = (body: object, added: string[] = []): RunQuestion & Offered => ({
  id: "proposal-agent", state: "pending", subject: { kind: "change" },
  request: { target: { kind: "workflow", id: "persona-note" }, base_hash: null, proposed_hash: "e".repeat(64), rights_delta: { added, removed: [] } },
  options: ["approve"], binding: "f".repeat(64), created_at: "2026-12-12T20:30:00Z", expires_at: "2099-12-12T21:00:00Z",
  change: { target_kind: "workflow", target_id: "persona-note", version: 1, proposed_hash: "e".repeat(64), rights_delta: { added, removed: [] },
    affected_readers: [], sentence: "Quand une note arrive : demande au persona shopper…", definition: JSON.stringify(body, null, 2) },
})

afterEach(cleanup)

describe("a change proposal with persona steps", () => {
  it("reads every agent step, nested ones included, under the workflow's persona", () => {
    const read = agentAsks(parseDefinition(JSON.stringify(definition)))!
    expect(read.persona).toBe("shopper")
    expect(read.asks.map((ask) => [ask.step, ask.arguments, ask.maxOutputTokens, ask.timeoutS])).toEqual([
      ["classify", [["text", "event.payload.text"]], 64, 15],
      ["explain", [["text", "event.payload.text"], ["label", "classify.answer"]], 128, 20],
    ])
  })

  it("shows the persona, goal, data sent, ceilings and answer of an agent-only proposal that asks for no right, and activates it", () => {
    const answer = vi.fn(async () => {})
    const proposal = runQuestionOf(definition)
    expect(activatable(readDefinitions(proposal))).toBe(true)
    render(<ProposedDefinition offered={proposal} answer={answer} />)
    expect(screen.getByText("Droits demandés : aucun")).toBeTruthy()
    const section = screen.getByRole("region", { name: "Questions posées au persona" })
    expect(within(section).getByTitle("Shopper")).toBeTruthy()
    const first = section.querySelector<HTMLElement>('[data-agent-step="classify"]')!
    expect(first.querySelector("[data-agent-goal]")!.textContent).toBe(classify.agent.goal)
    expect(first.querySelector("[data-agent-arguments]")!.textContent).toBe("text = event.payload.text")
    expect(first.querySelector("[data-agent-limits]")!.textContent).toBe("64 jetons de réponse, 15 s")
    expect(first.textContent).toContain("classify.answer (texte)")
    expect(first.textContent).toContain("un seul, sans outil")
    expect(section.querySelector('[data-agent-step="explain"] [data-agent-arguments]')!.textContent).toBe("text = event.payload.textlabel = classify.answer")
    for (const words of ["ni outil, ni historique de vos conversations, ni faits mémorisés", "pas le coût total", "peut être facturé", "le modèle configuré pour lui au moment de l’exécution"]) {
      expect(section.textContent).toContain(words)
    }
    expect(document.querySelector('[data-section="proposal-mcp-calls"]')).toBeNull()
    fireEvent.click(screen.getByRole("button", { name: "Activer persona-note version 1" }))
    expect(answer).toHaveBeenCalledWith("accept")
  })

  it("shows both the MCP call and the persona steps of a mixed proposal", () => {
    const proposal = runQuestionOf({ ...definition, steps: [lookup, ...definition.steps] }, ["mcp:fixture/lookup"])
    expect(activatable(readDefinitions(proposal))).toBe(true)
    render(<ProposedDefinition offered={proposal} answer={async () => {}} />)
    expect(document.querySelector('[data-section="proposal-mcp-calls"] [data-mcp-call="mcp:fixture/lookup"]')).toBeTruthy()
    expect(document.querySelectorAll('[data-section="proposal-agent-steps"] [data-agent-step]')).toHaveLength(2)
  })

  it.each([
    ["an unknown tool", { ...classify, agent: { ...classify.agent, tools: ["curl"] } }],
    ["a tool listed twice", { ...classify, agent: { ...classify.agent, tools: ["read", "read"] } }],
    ["no turn allowed", { ...classify, agent: { ...classify.agent, max_turns: 0 } }],
    ["more than forty turns", { ...classify, agent: { ...classify.agent, max_turns: 41 } }],
    ["a result that is not an object schema", { ...classify, agent: { ...classify.agent, result: { type: "string" } } }],
    ["a blank goal", { ...classify, agent: { ...classify.agent, goal: "  " } }],
    ["no output ceiling", { ...classify, agent: { ...classify.agent, max_output_tokens: undefined } }],
  ])("refuses to activate a persona step with %s it cannot show as the engine runs it", (_, step) => {
    const proposal = runQuestionOf({ ...definition, steps: [{ ...definition.steps[1], then: [step] }] })
    expect(activatable(readDefinitions(proposal))).toBe(false)
    render(<ProposedDefinition offered={proposal} answer={async () => {}} />)
    expect(document.querySelector('[data-agent-check="unreadable"]')).toBeTruthy()
    expect(screen.queryByRole("button", { name: /^Activer/ })).toBeNull()
  })

  it("shows the tools of an agent step with the outside marker on the ones that can act, the turn limit and the result fields", () => {
    const research = { id: "research", agent: { ...classify.agent, tools: ["read", "grep", "bash", "write", "edit", "fetch", "workflow:send-report"], max_turns: 8,
      result: { type: "object", properties: { priority: { type: "string" }, count: { type: "integer" } }, required: ["priority"] } } }
    const proposal = runQuestionOf({ ...definition, steps: [research, ...definition.steps.slice(1)] })
    expect(activatable(readDefinitions(proposal))).toBe(true)
    render(<ProposedDefinition offered={proposal} answer={async () => {}} />)
    const step = document.querySelector<HTMLElement>('[data-agent-step="research"]')!
    expect([...step.querySelectorAll("[data-agent-tool]")].map((el) => [el.getAttribute("data-agent-tool"), !!el.querySelector("[data-agent-outside]")])).toEqual([
      ["read", false], ["grep", false], ["bash", true], ["write", true], ["edit", true], ["fetch", true], ["workflow:send-report", true],
    ])
    expect(step.querySelector("[data-agent-outside]")!.textContent).toBe(" · peut agir à l’extérieur")
    expect(step.querySelector("[data-agent-turns]")!.textContent).toBe("8 au plus")
    expect([...step.querySelectorAll("[data-agent-result] code")].map((el) => el.textContent)).toEqual(["research.result.priority", "research.result.count"])
    expect(step.querySelector("[data-agent-result]")!.textContent).toBe("research.result.priority (string)research.result.count (integer, facultatif)")
    expect(step.textContent).not.toContain("research.answer")
    expect(screen.getByRole("region", { name: "Questions posées au persona" }).textContent).toContain("peut agir à l’extérieur")
  })

  it("keeps a tool-free one-turn step as it was shown, with no tool list and no outside marker", () => {
    render(<ProposedDefinition offered={runQuestionOf(definition)} answer={async () => {}} />)
    const step = document.querySelector<HTMLElement>('[data-agent-step="classify"]')!
    expect(step.textContent).toContain("un seul, sans outil")
    expect(step.querySelector("[data-agent-tools], [data-agent-outside], [data-agent-result]")).toBeNull()
    expect(document.body.textContent).toContain("ni outil, ni historique de vos conversations")
  })

  it("reads the tools, turns and result of an agent step", () => {
    const read = agentAsks(parseDefinition(JSON.stringify({ ...definition, steps: [{ id: "s", agent: { ...classify.agent, tools: ["read", "workflow:w"], max_turns: 3, result: { type: "object", properties: { a: { type: "boolean" } } } } }] })))!
    expect(read.asks[0]).toMatchObject({ tools: ["read", "workflow:w"], maxTurns: 3, result: [["a", "boolean, facultatif"]] })
    expect(agentAsks(parseDefinition(JSON.stringify(definition)))!.asks[0]).toMatchObject({ tools: [], maxTurns: 1, result: null })
  })

  it("refuses a persona step with no workflow persona to show", () => {
    const { persona: _, ...anonymous } = definition
    expect(activatable(readDefinitions(runQuestionOf(anonymous)))).toBe(false)
  })
})

// Representative workflow graph with an approved bounded persona step.
const graph: WorkflowGraph = {
  nodes: [
    { id: "event", kind: "trigger", label: "owner.note@1" },
    { id: "classify", kind: "agent", label: "persona shopper : « GOAL-CLASSIFY: classify the supplied text. Reply priority or routine. » (64 jetons max, 15 s, 3 tours max, outils : read)" },
    { id: "check", kind: "if", label: "si classify.answer == 'priority'" },
    { id: "yes", kind: "output", label: "matched = True" },
    { id: "no", kind: "output", label: "matched = False" },
    { id: "result", kind: "output", label: "answer = classify.answer" },
  ],
  edges: [
    { from: "event", to: "classify" }, { from: "classify", to: "check" },
    { from: "check", to: "yes", label: "then" }, { from: "check", to: "no", label: "else" },
    { from: "yes", to: "result" }, { from: "no", to: "result" },
  ],
}
const workflow: WorkflowDetail = { id: "persona-note", state: "enabled", mode: "parallel", active_version: 1, subscriptions: [{ kind: "owner.note", version: 1 }], failure_streak: 0, outputs: [], graph }
const steps = definitionSteps({ steps: [classify, { id: "check", if: "x", then: [{ id: "yes", output: {} }], else: [{ id: "no", output: {} }] }, { id: "result", output: {} }] })
const runOf = (state: string, path: string[], failure_cause?: string): RunDetail => ({
  id: "run", workflow_id: "persona-note", definition_version: 1, state, event_kind: "owner.note@1", failure_cause,
  path: path.map((node_id) => ({ node_id, iteration: 0 })), truncated: false, outputs: [], effects: [],
})
const draw = (run?: RunDetail) => render(<WorkflowCanvas id="persona-note" graph={graph} steps={steps} selected={null} onSelect={() => {}} zoom={1}
  trace={runTrace(graph, workflow, run)} run={run} layout={layoutGraph(graph, steps)} positions={new Map()} move={() => {}} viewport={createRef()} movable />)
const node = (id: string) => document.querySelector<HTMLElement>(`[data-node-id="${id}"]`)!

describe("a persona step on the canvas and in a run", () => {
  it("draws the step as a Persona proposal with the engine's label", () => {
    draw()
    expect(node("classify").dataset.nodeKind).toBe("agent")
    expect(node("classify").textContent).toContain("Persona")
    expect(node("classify").textContent).toContain("persona shopper : « GOAL-CLASSIFY")
    expect(node("classify").textContent).toContain("3 tours max, outils : read")
  })

  it("says an answer was recorded only when the run went past the step", () => {
    const run = runOf("succeeded", ["classify", "check", "yes", "result"])
    expect(nodeRunStatus(graph.nodes[1], runTrace(graph, workflow, run), run)).toBe("Réponse enregistrée")
    const running = runOf("running", ["classify"])
    expect(nodeRunStatus(graph.nodes[1], runTrace(graph, workflow, running), running)).toBe("Dernière étape enregistrée")
  })

  it("shows a failed persona step as no answer, with its cause, and takes no branch", () => {
    const run = runOf("failed", [], "failure")
    draw(run)
    expect(node("classify").dataset.trace).toBe("stopped")
    expect(node("classify").getAttribute("aria-label")).toBe("Persona : classify. Aucune réponse enregistrée : l’étape a échoué (réponse vide, incomplète ou trop longue, ou données non transmises)")
    expect(["check", "yes", "no", "result"].map((id) => node(id).dataset.trace)).toEqual(["off", "off", "off", "off"])
    expect(takenBranch(runTrace(graph, workflow, run), "check")).toBeUndefined()
    const away = runOf("failed", [], "outside_service_unavailable")
    expect(nodeRunStatus(graph.nodes[1], runTrace(graph, workflow, away), away)).toBe("Aucune réponse enregistrée : le persona n’a pas pu être joint")
    const late = runOf("timed_out", [])
    expect(nodeRunStatus(graph.nodes[1], runTrace(graph, workflow, late), late)).toBe("Aucune réponse enregistrée : délai dépassé")
  })
})

describe("an agent step with tools of an MCP server", () => {
  it("names each as tool (server), and says it may act outside unless it only reads", () => {
    const step = { id: "think", agent: { goal: "Research.", arguments: {}, tools: ["mcp:searxng/search", "mcp:contextd/memory_search"], max_turns: 40, max_output_tokens: 16000, timeout_s: 1800 } }
    const ask = agentAsk(step)!
    expect(ask.maxTurns).toBe(40)
    render(<AgentAskFacts ask={ask} reading={["mcp:contextd/memory_search"]} />)
    const [outside, reads] = [...document.querySelectorAll("[data-agent-tool]")].map((tool) => tool.textContent)
    expect(outside).toBe("search (searxng) · peut agir à l’extérieur")
    expect(reads).toBe("memory_search (contextd)")
  })
})

describe("a step whose result may be asked again", () => {
  it("says so on each such step, and not on one without a result", () => {
    const agent = { goal: "g", arguments: {}, tools: ["fetch"], max_turns: 8, max_output_tokens: 10, timeout_s: 5 }
    const typed = { id: "typed", agent: { ...agent, result: { type: "object", properties: { n: { type: "integer" } }, required: ["n"] } } }
    const free = { id: "free", agent: { ...agent, tools: [], max_turns: 1 } }
    render(<ProposedDefinition offered={runQuestionOf({ ...definition, steps: [typed, free] })} answer={async () => {}} />)
    const said = "redemandée deux fois au plus"
    expect(document.querySelector('[data-agent-step="typed"]')!.textContent).toContain(said)
    expect(document.querySelector('[data-agent-step="free"]')!.textContent).not.toContain(said)
    expect(document.querySelector('[data-section="proposal-agent-steps"]')!.textContent).not.toContain("deux de plus")
    expect(document.body.textContent!.split(said).length - 1).toBeGreaterThanOrEqual(2)
  })
})
