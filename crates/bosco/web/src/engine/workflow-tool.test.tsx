// @vitest-environment jsdom
import { createRef } from "react"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { activatable, decisions, mcpCalls, toolCall, type RunQuestion, type RunDetail, type WorkflowDetail } from "./api"
import { readDefinitions, parseDefinition } from "./definition"
import { acceptedDefinition, ProposedDefinition } from "./proposed-definition"
import { nodeRunStatus, WorkflowCanvas } from "./workflow-canvas"
import { definitionSteps, layoutGraph, runTrace, type WorkflowGraph } from "./workflow-graph"
import { EngineWorkflows } from "./workflows"
import type { Offered } from "./definition"

const jsonReply = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } })
const settle = () => act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)) })

// The workflow night-runs/workflow-mcp.py proposes: one MCP call, then a condition on its result,
// here with a second call nested in the condition's then branch and the first repeated in else.
const lookup = { id: "lookup", tool: { server: "fixture", name: "lookup", arguments: { value: "event.payload.reference" }, result: { matched: { type: "boolean" }, value: { type: "string" } } } }
const definition = {
  lang: 1, kind: "workflow", id: "fixture-note", persona: "bosco", mode: "parallel", sensitivity: "private", inputs: [],
  subscribe: [{ event: "owner.note@1" }], limits: { allowance_s: 60 },
  outputs: { matched: { type: "boolean" }, reference: { type: "string" } },
  steps: [
    lookup,
    { id: "match", if: "lookup.matched", then: [
      { id: "notify", tool: { server: "fixture", name: "notify", arguments: { text: "lookup.value" }, result: { ok: { type: "boolean" } } } },
      { id: "yes", output: { matched: "True" } },
    ], else: [{ ...lookup, id: "again" }, { id: "no", output: { matched: "False" } }] },
    { id: "reference", output: { reference: "event.payload.reference" } },
  ],
}
const decideDefinition = (model: string | undefined, args: unknown = { text: "event.payload.text" }) => ({
  ...definition,
  steps: [{ id: "choose", ...(model ? { model } : {}), decide: { question: "Which category?", ...(args !== null ? { arguments: args } : {}), answers: {
    keep: [{ id: "nested", ...(model ? { model } : {}), decide: { question: "Keep which item?", answers: { yes: [], no: [], unsure: [] } } }],
    skip: [], unsure: [],
  } } }],
})
const RIGHTS = ["mcp:fixture/lookup", "mcp:fixture/notify"]
const proposalWith = (added: string[], extra: { removed?: string[]; definition?: unknown } = {}): RunQuestion & Offered => {
  const delta = { added, removed: extra.removed ?? [] }
  return {
    id: "proposal-mcp", state: "pending", subject: { kind: "change" },
    request: { target: { kind: "workflow", id: "fixture-note" }, base_hash: null, proposed_hash: "c".repeat(64), rights_delta: delta },
    options: ["approve"], binding: "d".repeat(64), created_at: "2026-12-12T19:00:00Z", expires_at: "2099-12-12T20:00:00Z",
    change: { target_kind: "workflow", target_id: "fixture-note", version: 1, proposed_hash: "c".repeat(64), rights_delta: delta,
      affected_readers: [], sentence: "Quand une note arrive : appelle l’outil fixture/lookup…", definition: JSON.stringify(extra.definition ?? definition, null, 2) },
  }
}

afterEach(() => { cleanup(); vi.unstubAllGlobals(); window.location.hash = "" })

describe("a change proposal asking for MCP calls", () => {
  it("reads every call of its tool steps, nested ones included", () => {
    const proposal = proposalWith(RIGHTS)
    const read = mcpCalls(readDefinitions(proposal).proposed)!
    expect([read.persona, read.calls.map((call) => `${call.step}:${call.server}/${call.name}`)])
      .toEqual(["bosco", ["lookup:fixture/lookup", "notify:fixture/notify", "again:fixture/lookup"]])
    expect(activatable(readDefinitions(proposal))).toBe(true)
  })

  it("reads a tool call inside a loop body", () => {
    const loopDefinition = { ...definition, steps: [
      { id: "each", loop: { over: "event.payload.items", max: 3, as: "item", do: [
        { id: "loop_lookup", tool: { server: "fixture", name: "lookup", arguments: { value: "item" }, result: { matched: { type: "boolean" } } } },
      ] } },
      { id: "reference", output: { reference: "event.payload.reference" } },
    ] }
    const proposal = proposalWith(["mcp:fixture/lookup"], { definition: loopDefinition })
    expect(mcpCalls(readDefinitions(proposal).proposed)!.calls.map((call) => `${call.step}:${call.server}/${call.name}`))
      .toEqual(["loop_lookup:fixture/lookup"])
    expect(activatable(readDefinitions(proposal))).toBe(true)
  })

  it("shows the persona, each call, what it sends and keeps, and what activation does not grant", () => {
    const answer = vi.fn(async () => {})
    render(<ProposedDefinition offered={proposalWith(RIGHTS)} answer={answer} />)
    const calls = screen.getByRole("region", { name: "Appels d’outils MCP demandés" })
    expect(within(calls).getByTitle("Bosco")).toBeTruthy()
    expect([...calls.querySelectorAll("[data-mcp-call]")].map((li) => li.getAttribute("data-mcp-call"))).toEqual(["mcp:fixture/lookup", "mcp:fixture/notify", "mcp:fixture/lookup"])
    const first = calls.querySelector<HTMLElement>('[data-mcp-call="mcp:fixture/lookup"]')!
    expect(first.textContent).toContain("value = event.payload.reference")
    expect(first.textContent).toContain("lookup.matched (boolean)")
    expect(calls.textContent).toContain("ne donne pas l’outil au persona et ne crée aucune règle")
    expect(screen.getByText("Droits demandés : ajoute mcp:fixture/lookup, mcp:fixture/notify")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Activer fixture-note version 1" }))
    expect(answer).toHaveBeenCalledWith("accept")
  })

  it("describes list and object result shapes in French on the proposal and in the call reader", () => {
    const offers = { type: "array", items: { type: "object", required: ["title", "url", "price"], properties: {
      title: { type: "string" }, url: { type: "string" }, price: { type: "number" }, note: { type: "string" },
    } } }
    const meta = { type: "object", required: ["name", "tags"], properties: {
      name: { type: "string" }, tags: { type: "array", items: { type: "string" } }, description: { type: "string" },
    } }
    const deep = { type: "array", items: { type: "object", required: ["tags"], properties: {
      tags: { type: "array", items: { type: "string" } },
    } } }
    const shaped = { ...lookup, tool: { ...lookup.tool, result: { offers, meta, deep } } }
    expect(toolCall(shaped)?.result).toEqual([
      ["offers", "liste de : title (string), url (string), price (number), note (string, facultatif)"],
      ["meta", "objet : name (string), tags (liste de string), description (string, facultatif)"],
      ["deep", "liste de : tags (liste de string)"],
    ])
    const body = { ...definition, steps: [shaped, { id: "reference", output: { reference: "event.payload.reference" } }] }
    render(<ProposedDefinition offered={proposalWith(["mcp:fixture/lookup"], { definition: body })} answer={async () => {}} />)
    const section = screen.getByRole("region", { name: "Appels d’outils MCP demandés" })
    expect(section.textContent).toContain("lookup.offers (liste de : title (string), url (string), price (number), note (string, facultatif))")
    expect(section.textContent).toContain("lookup.meta (objet : name (string), tags (liste de string), description (string, facultatif))")
  })

  it.each([
    ["an unknown keyword", { type: "array", items: { type: "string" }, minItems: 1 }],
    ["four nested containers", { type: "array", items: { type: "array", items: { type: "array", items: { type: "array", items: { type: "string" } } } } }],
    ["an undeclared required property", { type: "object", properties: { title: { type: "string" } }, required: ["titel"] }],
  ])("treats %s in a tool result field as unreadable", (_, field) => {
    const bad = { ...lookup, tool: { ...lookup.tool, result: { offers: field } } }
    expect(toolCall(bad)).toBeNull()
    const badProposal = proposalWith(["mcp:fixture/lookup"], { definition: { ...definition, steps: [bad, definition.steps[2]] } })
    expect(activatable(readDefinitions(badProposal))).toBe(false)
    render(<ProposedDefinition offered={badProposal} answer={async () => {}} />)
    expect(screen.getByText(/Appel d’outil illisible/)).toBeTruthy()
  })

  it("shows explicit and normalized default decision models, declared data, branches and cost limits", () => {
    const explicit = proposalWith([], { definition: decideDefinition("vendor/other-model") })
    const answer = vi.fn(async () => {})
    const { container, rerender } = render(<ProposedDefinition offered={explicit} answer={answer} />)
    const section = container.querySelector<HTMLElement>('[data-section="proposal-decision"]')!
    expect(section.textContent).toContain("vendor/other-model")
    expect(section.textContent).toContain("text = event.payload.text")
    expect(section.textContent).toContain("keep · skip · unsure")
    expect(section.textContent).toContain("choix explicite du modèle")
    expect(section.textContent).toContain("prix, le coût réel et tout budget financier sont indisponibles")
    expect(section.querySelectorAll("[data-decision-step]")).toHaveLength(2)
    expect(activatable(readDefinitions(explicit))).toBe(true)
    expect(decisions(parseDefinition(JSON.stringify(decideDefinition(undefined))))?.[0]).toMatchObject({ model: "omniroute/openrouter/typesafe/jev-1.14", defaultModel: true })
    const normalizedDefault = decideDefinition("omniroute/openrouter/typesafe/jev-1.14")
    rerender(<ProposedDefinition offered={proposalWith([], { definition: normalizedDefault })} answer={answer} />)
    expect(container.querySelector('[data-decision-model]')?.textContent).toContain("modèle par défaut")
  })

  it.each([
    ["malformed arguments", { ...decideDefinition("vendor/model"), steps: [{ id: "choose", model: "vendor/model", decide: { question: "Q?", arguments: [], answers: { yes: [], no: [], unsure: [] } } }] }],
    ["malformed branches", { ...decideDefinition("vendor/model"), steps: [{ id: "choose", model: "vendor/model", decide: { question: "Q?", arguments: {}, answers: { yes: [], no: [] } } }] }],
  ])("blocks approval for %s", (_, invalidDefinition) => {
    const proposal = proposalWith([], { definition: invalidDefinition })
    const { container } = render(<ProposedDefinition offered={proposal} answer={async () => {}} />)
    expect(activatable(readDefinitions(proposal))).toBe(false)
    expect(container.querySelector('[data-decision-check="unreadable"]')).toBeTruthy()
    expect(screen.queryByRole("button", { name: /^Activer/ })).toBeNull()
  })

  it("renders decision proposals as a responsive single-column detail list", () => {
    const { container } = render(<ProposedDefinition offered={proposalWith([], { definition: decideDefinition("vendor/model") })} answer={async () => {}} />)
    const section = container.querySelector('[data-section="proposal-decision"]')!
    expect(section.className).toContain("flex-col")
    expect(section.querySelector("dl")?.className).toContain("minmax(0,1fr)")
  })

  it("treats omitted arguments as no projected data and uses the normalized default model", () => {
    const proposal = proposalWith([], { definition: { ...decideDefinition("omniroute/openrouter/typesafe/jev-1.14"), steps: [{ id: "choose", decide: { question: "Q?", answers: { yes: [], no: [], unsure: [] } } }] } })
    const { container } = render(<ProposedDefinition offered={proposal} answer={async () => {}} />)
    const section = container.querySelector<HTMLElement>('[data-section="proposal-decision"]')!
    expect(section.textContent).toContain("aucun argument déclaré")
    expect(section.textContent).toContain("modèle par défaut")
    expect(activatable(readDefinitions(proposal))).toBe(true)
  })

  it("accepts empty arguments and long nonempty expressions without parsing N0 in the browser", () => {
    const empty = { ...decideDefinition("vendor/model"), steps: [{ id: "choose", model: "vendor/model", decide: { question: "Q?", arguments: {}, answers: { yes: [], no: [], unsure: [] } } }] }
    const emptyProposal = proposalWith([], { definition: empty })
    const { container, rerender } = render(<ProposedDefinition offered={emptyProposal} answer={async () => {}} />)
    expect(activatable(readDefinitions(emptyProposal))).toBe(true)
    expect(container.querySelector('[data-decision-arguments]')?.textContent).toContain("aucun argument déclaré")
    const expression = `dates.hour(${"now.".repeat(1300)}now)`
    const long = { ...decideDefinition("vendor/model"), steps: [{ id: "choose", model: "vendor/model", decide: { question: "Q?", arguments: { derived: expression }, answers: { yes: [], no: [], unsure: [] } } }] }
    const longProposal = proposalWith([], { definition: long })
    rerender(<ProposedDefinition offered={longProposal} answer={async () => {}} />)
    expect(activatable(readDefinitions(longProposal))).toBe(true)
    expect(container.querySelector('[data-decision-arguments]')?.textContent).toContain(expression)
    expect(container.querySelector('[data-decision-arguments] script')).toBeNull()
  })

  it("displays valid N0 literal and function expressions as text", () => {
    const expressive = { ...decideDefinition("vendor/model", { level: "'HIGH'", hour: "dates.hour(now)" }),
      steps: [{ id: "choose", model: "vendor/model", decide: { question: "Q?", arguments: { level: "'HIGH'", hour: "dates.hour(now)" }, answers: { yes: [], no: [], unsure: [] } } }] }
    const proposal = proposalWith([], { definition: expressive })
    const { container } = render(<ProposedDefinition offered={proposal} answer={async () => {}} />)
    const section = container.querySelector<HTMLElement>('[data-section="proposal-decision"]')!
    expect(section.textContent).toContain("level = 'HIGH'")
    expect(section.textContent).toContain("hour = dates.hour(now)")
    expect(section.querySelector("script")).toBeNull()
    expect(activatable(readDefinitions(proposal))).toBe(true)
  })

  it("says why a proposal with a call it cannot read cannot be approved, and offers no Activer", () => {
    const bad = { ...definition, steps: [{ id: "x", tool: { server: "Bad/Server", name: "lookup", result: {} } }] }
    render(<ProposedDefinition offered={proposalWith(RIGHTS, { definition: bad })} answer={async () => {}} />)
    expect(document.querySelector('[data-tool-check="unreadable"]')?.textContent).toContain("Appel d’outil illisible")
    expect(screen.queryByRole("button", { name: /^Activer/ })).toBeNull()
    expect(screen.getByText("Cette proposition ne s’active pas depuis cette page.")).toBeTruthy()
  })

})

// GET /api/v1/workflows/fixture-note draws the workflow-mcp.py definition this way.
const graph: WorkflowGraph = {
  nodes: [
    { id: "event", kind: "trigger", label: "owner.note@1" },
    { id: "lookup", kind: "tool", label: "outil fixture/lookup" },
    { id: "match", kind: "if", label: "si lookup.matched" },
    { id: "yes", kind: "output", label: "matched = True" },
    { id: "no", kind: "output", label: "matched = False" },
    { id: "reference", kind: "output", label: "reference = event.payload.reference" },
  ],
  edges: [
    { from: "event", to: "lookup" }, { from: "lookup", to: "match" },
    { from: "match", to: "yes", label: "then" }, { from: "match", to: "no", label: "else" },
    { from: "yes", to: "reference" }, { from: "no", to: "reference" },
  ],
}
const workflow: WorkflowDetail = { id: "fixture-note", state: "enabled", mode: "parallel", active_version: 1, subscriptions: [{ kind: "owner.note", version: 1 }], failure_streak: 0, outputs: [], graph }
const steps = definitionSteps({ steps: [lookup, { id: "match", if: "lookup.matched", then: [{ id: "yes", output: {} }], else: [{ id: "no", output: {} }] }, { id: "reference", output: {} }] })
const runOf = (state: string, path: string[], effect?: string): RunDetail => ({
  id: "run", workflow_id: "fixture-note", definition_version: 1, state, event_kind: "owner.note@1",
  path: path.map((node_id) => ({ node_id, iteration: 0 })), truncated: false, outputs: [],
  effects: effect ? [{ node_id: "lookup", iteration: 0, attempt: 1, class: "non_idempotent", state: effect }] : [],
})
const status = (run: RunDetail) => nodeRunStatus(graph.nodes[1], runTrace(graph, workflow, run), run)

describe("an MCP tool step on the canvas and in a run", () => {
  it("draws the call as an Outil MCP proposal naming its server and tool", () => {
    render(<WorkflowCanvas id="fixture-note" graph={graph} steps={steps} selected={null} onSelect={() => {}} zoom={1} trace={undefined}
      layout={layoutGraph(graph, steps)} positions={new Map()} move={() => {}} viewport={createRef()} movable />)
    const proposal = document.querySelector<HTMLElement>('[data-node-id="lookup"]')!
    expect(proposal.dataset.nodeKind).toBe("tool")
    expect(proposal.textContent).toContain("Outil MCP")
    expect(proposal.textContent).toContain("outil fixture/lookup")
  })

  it("reads each effect state without calling a sent call a success", () => {
    expect(status(runOf("succeeded", ["lookup", "match", "yes", "reference"], "sent"))).toBe("Appel envoyé, résultat enregistré")
    expect(status(runOf("failed", [], "sent"))).toBe("Appel envoyé, réponse inutilisable : l’étape a échoué")
    expect(status(runOf("failed", [], "refused"))).toBe("Appel refusé avant l’envoi : rien n’est parti")
    expect(status(runOf("failed", [], "failed"))).toBe("Appel échoué : le serveur l’a rejeté ou a répondu en erreur")
    expect(status({ ...runOf("failed", [], "failed"), failure_cause: "outside_service_unavailable" })).toBe("Service extérieur indisponible : l’étape n’a pas eu de réponse")
    expect(status(runOf("stopped", [], "unknown"))).toContain("Issue inconnue : l’appel a pu agir")
    expect(status(runOf("failed", []))).toBe("Échec à cette étape")
  })

  it("marks a refused call on its proposal and leaves the rest of the path untaken", () => {
    const run = runOf("failed", [], "refused")
    render(<WorkflowCanvas id="fixture-note" graph={graph} steps={steps} selected={null} onSelect={() => {}} zoom={1} trace={runTrace(graph, workflow, run)} run={run}
      layout={layoutGraph(graph, steps)} positions={new Map()} move={() => {}} viewport={createRef()} movable />)
    const proposal = document.querySelector<HTMLElement>('[data-node-id="lookup"]')!
    expect([proposal.dataset.effect, proposal.dataset.trace]).toEqual(["refused", "stopped"])
    expect(proposal.getAttribute("aria-label")).toBe("Outil MCP : lookup. Appel refusé avant l’envoi : rien n’est parti")
    expect(["match", "yes", "no", "reference"].map((id) => document.querySelector<HTMLElement>(`[data-node-id="${id}"]`)!.dataset.trace)).toEqual(["off", "off", "off", "off"])
  })
})

describe("the workflow inspector of a tool step", () => {
  it("describes a list of objects rather than printing its raw type", async () => {
    window.location.hash = "#workflows/fixture-note"
    const shaped = { ...lookup, tool: { ...lookup.tool, result: { offers: { type: "array", items: {
      type: "object", required: ["title", "url", "price"], properties: {
        title: { type: "string" }, url: { type: "string" }, price: { type: "number" }, note: { type: "string" },
      },
    } } } } }
    const body = { ...definition, steps: [shaped, { id: "reference", output: { reference: "event.payload.reference" } }] }
    const detail: WorkflowDetail = {
      ...workflow, persona: "bosco", graph: {
        nodes: [{ id: "lookup", kind: "tool", label: "outil fixture/lookup" }, { id: "reference", kind: "output", label: "reference = event.payload.reference" }],
        edges: [{ from: "lookup", to: "reference" }],
      },
    }
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
      const path = String(input)
      if (path.startsWith("/api/v1/workflows?")) return jsonReply({ items: [detail], watermark: 0 })
      if (path === "/api/v1/workflows/fixture-note") return jsonReply(detail)
      if (path === "/api/v1/workflows/fixture-note/definition") return jsonReply({ definition: body, persona: "bosco", version: 1 })
      if (path.startsWith("/api/v1/runs?")) return jsonReply({ items: [], watermark: 0 })
      if (path === "/api/v1/sources/webhook") return jsonReply({ status: "unprovisioned", configured: false, listener_eligible: false, accepting: false })
      return new Response(null, { status: 404 })
    }))
    render(<EngineWorkflows onSignedOut={() => {}} proposals={[]} />)
    await settle()
    await waitFor(() => expect(document.querySelector('[data-step-id="lookup"]')).toBeTruthy())
    fireEvent.click(screen.getByRole("tab", { name: "Étapes" }))
    fireEvent.click(document.querySelector('[data-step-id="lookup"]')!)
    await settle()
    const settings = document.querySelector<HTMLElement>('[data-section="tool-settings"]')!
    expect(settings.textContent).toContain("lookup.offers (liste de : title (string), url (string), price (number), note (string, facultatif))")
  })
})

describe("a step on an app", () => {
  const step = { id: "put", tool: { server: "app:watch", name: "add", access: "write", arguments: { title: "found.title" }, result: { count: { type: "integer" } } } }
  const calls = { ...definition, steps: [step] }
  const proposal = proposalWith(["mcp:app:watch/add"], { definition: calls })

  it("can be approved, and says which app, which action and that it writes", async () => {
    expect(activatable(readDefinitions(proposal))).toBe(true)
    render(<ProposedDefinition offered={proposal} answer={async () => {}} />)
    await settle()
    const section = document.querySelector<HTMLElement>("[data-section=proposal-mcp-calls]")!
    expect(section.textContent).toContain("App")
    expect(section.textContent).toContain("watch")
    expect(section.textContent).toContain("écrit dans ses données")
    expect(section.textContent).toContain("Rien ne part vers l’extérieur")
    expect(section.textContent).not.toContain("règle écrite")
    expect(document.body.textContent).toContain("Écrit dans l’app watch (action add).")
  })

  it("is not approvable when it claims an access that is no access", () => {
    const bad = { ...definition, steps: [{ id: "put", tool: { ...step.tool, access: "both" } }] }
    expect(activatable(readDefinitions(proposalWith(["mcp:app:watch/add"], { definition: bad })))).toBe(false)
  })
})

describe("a workflow whose app no longer fits", () => {
  it("says so on its page, in words", async () => {
    vi.stubGlobal("fetch", vi.fn(async (path: string) => path.endsWith("/pause") ? jsonReply({ paused: false, sentences: [], catch_up: [] })
      : path.startsWith("/api/v1/workflows/fixture-note")
      ? jsonReply({ ...workflow, problem: "L’action « add » de l’app « Veille » demande maintenant « day »." })
      : path.startsWith("/api/v1/workflows") ? jsonReply({ items: [workflow] }) : jsonReply({ items: [] })))
    window.location.hash = "#workflows/fixture-note"
    render(<EngineWorkflows onSignedOut={() => {}} proposals={[]} />)
    await settle()
    expect(document.querySelector("[data-workflow-problem]")?.textContent).toContain("demande maintenant « day »")
  })
})
