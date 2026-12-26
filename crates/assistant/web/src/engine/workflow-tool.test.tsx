// @vitest-environment jsdom
import { createRef } from "react"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { activatable, decisions, rightsCheck, toolCall, type EngineCard, type RunDetail, type WorkflowDetail } from "./api"
import { cardDefinitions, parseDefinition } from "./definition"
import { answerAndDescribe, CardView } from "./cards"
import { nodeRunStatus, WorkflowCanvas } from "./workflow-canvas"
import { definitionSteps, layoutGraph, runTrace, type WorkflowGraph } from "./workflow-graph"
import { EngineWorkflows } from "./workflows"

const jsonReply = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } })
const settle = () => act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)) })

// The workflow night-runs/workflow-mcp.py proposes: one MCP call, then a condition on its result,
// here with a second call nested in the condition's then branch and the first repeated in else.
const lookup = { id: "lookup", tool: { server: "fixture", name: "lookup", arguments: { value: "event.payload.reference" }, result: { matched: { type: "boolean" }, value: { type: "string" } } } }
const definition = {
  lang: 1, kind: "workflow", id: "fixture-note", persona: "coordinator", mode: "parallel", sensitivity: "private", inputs: [],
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
const cardWith = (added: string[], extra: { removed?: string[]; request?: string[]; definition?: unknown } = {}): EngineCard => {
  const delta = { added, removed: extra.removed ?? [] }
  return {
    id: "card-mcp", state: "pending", subject: { kind: "change", change_id: "change-mcp" },
    request: { target: { kind: "workflow", id: "fixture-note" }, base_hash: null, proposed_hash: "c".repeat(64), rights_delta: { ...delta, added: extra.request ?? added } },
    options: ["approve"], urgent: false, binding: "d".repeat(64), created_at: "2026-12-12T19:00:00Z", expires_at: "2099-12-12T20:00:00Z",
    change: { target_kind: "workflow", target_id: "fixture-note", version: 1, proposed_hash: "c".repeat(64), rights_delta: delta,
      affected_readers: [], sentence: "Quand une note arrive : appelle l’outil fixture/lookup…", definition: JSON.stringify(extra.definition ?? definition, null, 2) },
  }
}

afterEach(() => { cleanup(); vi.unstubAllGlobals(); window.location.hash = "" })

describe("a change card asking for MCP calls", () => {
  it("is approvable only with exactly the distinct calls of its tool steps, nested ones included", () => {
    const card = cardWith(RIGHTS)
    const check = rightsCheck(cardDefinitions(card))
    expect(check.kind).toBe("tools")
    expect(check.kind === "tools" && [check.persona, check.calls.map((call) => `${call.step}:${call.server}/${call.name}`)])
      .toEqual(["coordinator", ["lookup:fixture/lookup", "notify:fixture/notify", "again:fixture/lookup"]])
    expect(activatable(cardDefinitions(card))).toBe(true)
    expect(activatable(cardDefinitions(cardWith([], { definition: { ...definition, steps: [definition.steps[2]] } })))).toBe(true)
  })

  it.each([
    ["an unknown right", cardWith([...RIGHTS, "mail"]), "droit non reconnu : mail"],
    ["a malformed right", cardWith(["mcp:/lookup", "mcp:fixture/notify"]), "droit non reconnu"],
    ["a missing nested call", cardWith(["mcp:fixture/lookup"]), "ne correspondent pas"],
    ["an extra call", cardWith([...RIGHTS, "mcp:fixture/zap"]), "ne correspondent pas"],
    ["unsorted rights", cardWith([...RIGHTS].reverse()), "ne correspondent pas"],
    ["a duplicate right", cardWith([RIGHTS[0], ...RIGHTS]), "ne correspondent pas"],
    ["a removed right without a base modification", cardWith(RIGHTS, { removed: ["mcp:fixture/old"] }), "ne correspondent pas"],
    ["a bound request asking otherwise", cardWith(RIGHTS, { request: ["mcp:fixture/lookup"] }), "demande liée"],
    ["a malformed tool step", cardWith(RIGHTS, { definition: { ...definition, steps: [{ id: "x", tool: { server: "Bad/Server", name: "lookup", result: {} } }] } }), "mal formé"],
    ["rights without a tool step", cardWith(["mcp:fixture/lookup"], { definition: { ...definition, steps: [] } }), "ne correspondent pas"],
    ["tool steps without rights", cardWith([]), "ne correspondent pas"],
  ])("refuses %s", (_, card, why) => {
    const check = rightsCheck(cardDefinitions(card))
    expect(check.kind).toBe("mismatch")
    expect(check.kind === "mismatch" && check.why).toContain(why)
    expect(activatable(cardDefinitions(card))).toBe(false)
  })

  it("counts a tool call inside a loop body among the rights the card asks for", () => {
    const loopDefinition = { ...definition, steps: [
      { id: "each", loop: { over: "event.payload.items", max: 3, as: "item", do: [
        { id: "loop_lookup", tool: { server: "fixture", name: "lookup", arguments: { value: "item" }, result: { matched: { type: "boolean" } } } },
      ] } },
      { id: "reference", output: { reference: "event.payload.reference" } },
    ] }
    const card = cardWith(["mcp:fixture/lookup"], { definition: loopDefinition })
    const check = rightsCheck(cardDefinitions(card))
    expect(check.kind).toBe("tools")
    expect(check.kind === "tools" && check.calls.map((call) => `${call.step}:${call.server}/${call.name}`))
      .toEqual(["loop_lookup:fixture/lookup"])
    expect(activatable(cardDefinitions(card))).toBe(true)
  })

  it("never activates a modification without its base or a card without a full binding", () => {
    const card = cardWith(RIGHTS)
    expect(activatable(cardDefinitions({ ...card, change: { ...card.change!, base_version: 1 } }))).toBe(false)
    expect(activatable(cardDefinitions({ ...card, binding: "short" }))).toBe(false)
  })

  it("shows the persona, each call, what it sends and keeps, and what activation does not grant", () => {
    const answer = vi.fn(async () => {})
    render(<CardView card={cardWith(RIGHTS)} onAnswer={answer} />)
    const calls = screen.getByRole("region", { name: "Appels d’outils MCP demandés" })
    expect(calls.dataset.rightsCheck).toBe("tools")
    expect(within(calls).getByTitle("Coordinateur")).toBeTruthy()
    expect([...calls.querySelectorAll("[data-mcp-call]")].map((li) => li.getAttribute("data-mcp-call"))).toEqual(["mcp:fixture/lookup", "mcp:fixture/notify", "mcp:fixture/lookup"])
    const first = calls.querySelector<HTMLElement>('[data-mcp-call="mcp:fixture/lookup"]')!
    expect(first.textContent).toContain("value = event.payload.reference")
    expect(first.textContent).toContain("lookup.matched (boolean)")
    expect(calls.textContent).toContain("ne donne pas l’outil au persona et ne crée aucune règle")
    expect(screen.getByText("Droits demandés : ajoute mcp:fixture/lookup, mcp:fixture/notify")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Activer fixture-note version 1" }))
    expect(answer).toHaveBeenCalledWith(expect.objectContaining({ id: "card-mcp" }), "approve")
  })

  it("describes list and object result shapes in French on the card and in the call reader", () => {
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
    render(<CardView card={cardWith(["mcp:fixture/lookup"], { definition: body })} onAnswer={async () => {}} />)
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
    const badCard = cardWith(["mcp:fixture/lookup"], { definition: { ...definition, steps: [bad, definition.steps[2]] } })
    expect(activatable(cardDefinitions(badCard))).toBe(false)
    render(<CardView card={badCard} onAnswer={async () => {}} />)
    expect(screen.getByText(/illisible ou un appel d’outil est mal formé/)).toBeTruthy()
  })

  it("shows explicit and normalized default decision models, declared data, branches and cost limits", () => {
    const explicit = cardWith([], { definition: decideDefinition("vendor/other-model") })
    const answer = vi.fn(async () => {})
    const { container, rerender } = render(<CardView card={explicit} onAnswer={answer} />)
    const section = container.querySelector<HTMLElement>('[data-section="card-decision"]')!
    expect(section.textContent).toContain("vendor/other-model")
    expect(section.textContent).toContain("text = event.payload.text")
    expect(section.textContent).toContain("keep · skip · unsure")
    expect(section.textContent).toContain("choix explicite du modèle")
    expect(section.textContent).toContain("prix, le coût réel et tout budget financier sont indisponibles")
    expect(section.querySelectorAll("[data-decision-step]")).toHaveLength(2)
    expect(activatable(cardDefinitions(explicit))).toBe(true)
    expect(decisions(parseDefinition(JSON.stringify(decideDefinition(undefined))))?.[0]).toMatchObject({ model: "omniroute/openrouter/typesafe/jev-1.14", defaultModel: true })
    const normalizedDefault = decideDefinition("omniroute/openrouter/typesafe/jev-1.14")
    rerender(<CardView card={cardWith([], { definition: normalizedDefault })} onAnswer={answer} />)
    expect(container.querySelector('[data-decision-model]')?.textContent).toContain("modèle par défaut")
  })

  it.each([
    ["malformed arguments", { ...decideDefinition("vendor/model"), steps: [{ id: "choose", model: "vendor/model", decide: { question: "Q?", arguments: [], answers: { yes: [], no: [], unsure: [] } } }] }],
    ["malformed branches", { ...decideDefinition("vendor/model"), steps: [{ id: "choose", model: "vendor/model", decide: { question: "Q?", arguments: {}, answers: { yes: [], no: [] } } }] }],
  ])("blocks approval for %s", (_, invalidDefinition) => {
    const card = cardWith([], { definition: invalidDefinition })
    const { container } = render(<CardView card={card} onAnswer={async () => {}} />)
    expect(activatable(cardDefinitions(card))).toBe(false)
    expect(container.querySelector('[data-decision-check="unreadable"]')).toBeTruthy()
    expect(screen.queryByRole("button", { name: /^Activer/ })).toBeNull()
  })

  it("renders decision cards as a responsive single-column detail list", () => {
    const { container } = render(<CardView card={cardWith([], { definition: decideDefinition("vendor/model") })} onAnswer={async () => {}} />)
    const section = container.querySelector('[data-section="card-decision"]')!
    expect(section.className).toContain("flex-col")
    expect(section.querySelector("dl")?.className).toContain("minmax(0,1fr)")
  })

  it("treats omitted arguments as no projected data and uses the normalized default model", () => {
    const card = cardWith([], { definition: { ...decideDefinition("omniroute/openrouter/typesafe/jev-1.14"), steps: [{ id: "choose", decide: { question: "Q?", answers: { yes: [], no: [], unsure: [] } } }] } })
    const { container } = render(<CardView card={card} onAnswer={async () => {}} />)
    const section = container.querySelector<HTMLElement>('[data-section="card-decision"]')!
    expect(section.textContent).toContain("aucun argument déclaré")
    expect(section.textContent).toContain("modèle par défaut")
    expect(activatable(cardDefinitions(card))).toBe(true)
  })

  it("accepts empty arguments and long nonempty expressions without parsing N0 in the browser", () => {
    const empty = { ...decideDefinition("vendor/model"), steps: [{ id: "choose", model: "vendor/model", decide: { question: "Q?", arguments: {}, answers: { yes: [], no: [], unsure: [] } } }] }
    const emptyCard = cardWith([], { definition: empty })
    const { container, rerender } = render(<CardView card={emptyCard} onAnswer={async () => {}} />)
    expect(activatable(cardDefinitions(emptyCard))).toBe(true)
    expect(container.querySelector('[data-decision-arguments]')?.textContent).toContain("aucun argument déclaré")
    const expression = `dates.hour(${"now.".repeat(1300)}now)`
    const long = { ...decideDefinition("vendor/model"), steps: [{ id: "choose", model: "vendor/model", decide: { question: "Q?", arguments: { derived: expression }, answers: { yes: [], no: [], unsure: [] } } }] }
    const longCard = cardWith([], { definition: long })
    rerender(<CardView card={longCard} onAnswer={async () => {}} />)
    expect(activatable(cardDefinitions(longCard))).toBe(true)
    expect(container.querySelector('[data-decision-arguments]')?.textContent).toContain(expression)
    expect(container.querySelector('[data-decision-arguments] script')).toBeNull()
  })

  it("displays valid N0 literal and function expressions as text", () => {
    const expressive = { ...decideDefinition("vendor/model", { level: "'HIGH'", hour: "dates.hour(now)" }),
      steps: [{ id: "choose", model: "vendor/model", decide: { question: "Q?", arguments: { level: "'HIGH'", hour: "dates.hour(now)" }, answers: { yes: [], no: [], unsure: [] } } }] }
    const card = cardWith([], { definition: expressive })
    const { container } = render(<CardView card={card} onAnswer={async () => {}} />)
    const section = container.querySelector<HTMLElement>('[data-section="card-decision"]')!
    expect(section.textContent).toContain("level = 'HIGH'")
    expect(section.textContent).toContain("hour = dates.hour(now)")
    expect(section.querySelector("script")).toBeNull()
    expect(activatable(cardDefinitions(card))).toBe(true)
  })

  it("says why a mismatched card cannot be approved and offers no Activer", () => {
    render(<CardView card={cardWith(["mcp:fixture/lookup"])} onAnswer={async () => {}} />)
    expect(document.querySelector('[data-rights-check="mismatch"]')?.textContent).toContain("ne correspondent pas")
    expect(screen.queryByRole("button", { name: /^Activer/ })).toBeNull()
    expect(screen.getByText("Cette carte ne se règle pas encore depuis cette page.")).toBeTruthy()
  })

  it("reports the engine's refusal at approval without calling it activated", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ code: "change_invalid" }), { status: 409, headers: { "content-type": "application/problem+json" } })))
    const outcome = await answerAndDescribe(cardWith(RIGHTS), "approve", () => {})
    expect(outcome).toEqual({ text: "Réponse non prise en compte pour « fixture-note » version 1 : la version proposée n’est plus valide ; la carte est retirée et rien n’a été activé.", bad: true })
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
  it("draws the call as an Outil MCP card naming its server and tool", () => {
    render(<WorkflowCanvas id="fixture-note" graph={graph} steps={steps} selected={null} onSelect={() => {}} zoom={1} trace={undefined}
      layout={layoutGraph(graph, steps)} positions={new Map()} move={() => {}} viewport={createRef()} movable />)
    const card = document.querySelector<HTMLElement>('[data-node-id="lookup"]')!
    expect(card.dataset.nodeKind).toBe("tool")
    expect(card.textContent).toContain("Outil MCP")
    expect(card.textContent).toContain("outil fixture/lookup")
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

  it("marks a refused call on its card and leaves the rest of the path untaken", () => {
    const run = runOf("failed", [], "refused")
    render(<WorkflowCanvas id="fixture-note" graph={graph} steps={steps} selected={null} onSelect={() => {}} zoom={1} trace={runTrace(graph, workflow, run)} run={run}
      layout={layoutGraph(graph, steps)} positions={new Map()} move={() => {}} viewport={createRef()} movable />)
    const card = document.querySelector<HTMLElement>('[data-node-id="lookup"]')!
    expect([card.dataset.effect, card.dataset.trace]).toEqual(["refused", "stopped"])
    expect(card.getAttribute("aria-label")).toBe("Outil MCP : lookup. Appel refusé avant l’envoi : rien n’est parti")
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
      ...workflow, persona: "coordinator", graph: {
        nodes: [{ id: "lookup", kind: "tool", label: "outil fixture/lookup" }, { id: "reference", kind: "output", label: "reference = event.payload.reference" }],
        edges: [{ from: "lookup", to: "reference" }],
      },
    }
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
      const path = String(input)
      if (path.startsWith("/api/v1/workflows?")) return jsonReply({ items: [detail], watermark: 0 })
      if (path === "/api/v1/workflows/fixture-note") return jsonReply(detail)
      if (path === "/api/v1/workflows/fixture-note/definition") return jsonReply({ definition: body, persona: "coordinator", version: 1 })
      if (path.startsWith("/api/v1/runs?")) return jsonReply({ items: [], watermark: 0 })
      if (path === "/api/v1/sources/webhook") return jsonReply({ status: "unprovisioned", configured: false, listener_eligible: false, accepting: false })
      return new Response(null, { status: 404 })
    }))
    render(<EngineWorkflows onSignedOut={() => {}} cards={[]} />)
    await settle()
    await waitFor(() => expect(document.querySelector('[data-step-id="lookup"]')).toBeTruthy())
    fireEvent.click(screen.getByRole("tab", { name: "Étapes" }))
    fireEvent.click(document.querySelector('[data-step-id="lookup"]')!)
    await settle()
    const settings = document.querySelector<HTMLElement>('[data-section="tool-settings"]')!
    expect(settings.textContent).toContain("lookup.offers (liste de : title (string), url (string), price (number), note (string, facultatif))")
  })
})

describe("a step on an extension", () => {
  const step = { id: "put", tool: { server: "extension:watch", name: "add", access: "write", arguments: { title: "found.title" }, result: { count: { type: "integer" } } } }
  const calls = { ...definition, steps: [step] }
  const card = cardWith(["mcp:extension:watch/add"], { definition: calls })

  it("can be approved, and says which extension, which action and that it writes", async () => {
    expect(rightsCheck(cardDefinitions(card)).kind).toBe("tools")
    expect(activatable(cardDefinitions(card))).toBe(true)
    render(<CardView card={card} onAnswer={async () => {}} />)
    await settle()
    const section = document.querySelector<HTMLElement>("[data-section=card-mcp-calls]")!
    expect(section.textContent).toContain("Extension")
    expect(section.textContent).toContain("watch")
    expect(section.textContent).toContain("écrit dans ses données")
    expect(section.textContent).toContain("Rien ne part vers l’extérieur")
    expect(section.textContent).not.toContain("règle écrite")
    expect(document.body.textContent).toContain("Écrit dans l’extension watch (action add).")
  })

  it("is not approvable when it claims an access that is no access", () => {
    const bad = { ...definition, steps: [{ id: "put", tool: { ...step.tool, access: "both" } }] }
    expect(rightsCheck(cardDefinitions(cardWith(["mcp:extension:watch/add"], { definition: bad }))).kind).toBe("mismatch")
  })
})

describe("a workflow whose extension no longer fits", () => {
  it("says so on its page, in words", async () => {
    vi.stubGlobal("fetch", vi.fn(async (path: string) => path.startsWith("/api/v1/workflows/fixture-note")
      ? jsonReply({ ...workflow, problem: "L’action « add » de l’extension « Veille » demande maintenant « day »." })
      : path.startsWith("/api/v1/workflows") ? jsonReply({ items: [workflow] }) : jsonReply({ items: [] })))
    window.location.hash = "#workflows/fixture-note"
    render(<EngineWorkflows onSignedOut={() => {}} cards={[]} />)
    await settle()
    expect(document.querySelector("[data-workflow-problem]")?.textContent).toContain("demande maintenant « day »")
  })
})
