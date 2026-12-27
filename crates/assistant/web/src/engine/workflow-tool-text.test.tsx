// @vitest-environment jsdom
import { toolWords } from "./workflow-tool-text"
import { cleanup, render, screen, within } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import { activatable, rightsCheck, type EngineCard, type RunDetail, type WorkflowDetail } from "./api"
import { readDefinitions } from "./definition"
import { ProposedDefinition } from "./cards"
import { kindOf, nodeDescription, nodeRunStatus } from "./workflow-canvas"
import { runTrace, type WorkflowGraph } from "./workflow-graph"
import { textCall } from "./workflow-tool-text"

const read = { id: "page", tool: { native: "read", arguments: { path: "'notes.md'" }, text: { max_bytes: 4000, too_long: "truncate" } } }
const mcp = { id: "help", tool: { server: "docs", name: "get", arguments: {}, text: { max_bytes: 10, too_long: "refuse" } } }
const cardOf = (added: string[]): EngineCard => {
  const delta = { added, removed: [] }
  const definition = { lang: 1, kind: "workflow", id: "lire", persona: "budget", steps: [{ id: "c", if: "True", then: [read], else: [mcp] }] }
  return {
    id: "card", state: "pending", subject: { kind: "change", change_id: "c" }, request: { rights_delta: delta }, options: ["approve"],
    binding: "d".repeat(64), created_at: "2026-12-22T09:00:00Z", expires_at: "2099-12-22T09:00:00Z",
    change: { target_kind: "workflow", target_id: "lire", version: 1, proposed_hash: "c".repeat(64), rights_delta: delta, affected_readers: [], sentence: "…", definition: JSON.stringify(definition) },
  }
}
afterEach(cleanup)

describe("a tool step that keeps a text", () => {
  it("is read only in the engine's shape", () => {
    expect(textCall(read)).toEqual({ step: "page", name: "read", arguments: [["path", "'notes.md'"]], maxBytes: 4000, truncates: true })
    expect(textCall(mcp)).toEqual({ step: "help", server: "docs", name: "get", arguments: [], maxBytes: 10, truncates: false })
    for (const tool of [
      { ...read.tool, native: "bash" }, { ...read.tool, server: "docs" }, { ...read.tool, result: {} }, { ...read.tool, text: undefined },
      { ...read.tool, text: { max_bytes: 40_000, too_long: "refuse" } }, { ...read.tool, text: { max_bytes: 10, too_long: "ask" } },
      { ...read.tool, arguments: { path: 1 } }, { ...mcp.tool, server: "" },
    ]) expect(textCall({ id: "x", tool })).toBeNull()
  })

  it("is shown on the card with its exact tool, what it sends and what a longer text does", () => {
    render(<ProposedDefinition offered={cardOf(["mcp:docs/get", "native:read"])} answer={async () => {}} />)
    const section = screen.getByRole("region", { name: "Textes lus par des outils" })
    expect([...section.querySelectorAll("[data-text-call]")].map((item) => item.getAttribute("data-text-call"))).toEqual(["native:read", "mcp:docs/get"])
    expect(section.textContent).toContain("read (outil natif, lecture seule)")
    expect(section.textContent).toContain("path = 'notes.md'")
    expect(section.textContent).toContain("au plus 4000 octets ; un texte plus long est coupé et page.truncated vaut vrai")
    expect(section.textContent).toContain("au plus 10 octets ; un texte plus long fait échouer l’étape")
    expect(section.textContent).toContain("reste dans le dossier de travail du persona")
  })

  it("is approvable only with exactly the rights of its text calls", () => {
    const card = cardOf(["mcp:docs/get", "native:read"])
    expect(rightsCheck(readDefinitions(card)).kind).toBe("tools")
    expect(activatable(readDefinitions(card))).toBe(true)
    for (const added of [[], ["native:read"], ["mcp:docs/get"], ["mcp:docs/get", "native:glob"], ["native:read", "mcp:docs/get"], ["mcp:docs/get", "native:bash"]])
      expect(activatable(readDefinitions(cardOf(added)))).toBe(false)
    const wrong = cardOf(["mcp:docs/get", "native:read"])
    wrong.change!.definition = wrong.change!.definition.replace('"truncate"', '"ask"')
    expect(activatable(readDefinitions(wrong))).toBe(false)
  })

  it("offers Activer and names the persona, without an empty MCP list", () => {
    render(<ProposedDefinition offered={cardOf(["mcp:docs/get", "native:read"])} answer={async () => {}} />)
    expect(screen.getByRole("button", { name: "Activer lire version 1" })).toBeTruthy()
    expect(screen.queryByRole("region", { name: "Appels d’outils MCP demandés" })).toBeNull()
    expect(within(screen.getByRole("region", { name: "Textes lus par des outils" })).getByTitle("Budget")).toBeTruthy()
  })

  it("lists a native right a modification drops", () => {
    const card = cardOf([])
    const change = card.change!
    change.base_version = 1
    change.base_definition = change.definition
    change.definition = JSON.stringify({ lang: 1, kind: "workflow", id: "lire", persona: "budget", steps: [] })
    change.rights_delta = { added: [], removed: ["mcp:docs/get", "native:read"] }
    card.request = { rights_delta: change.rights_delta }
    expect(activatable(readDefinitions(card))).toBe(true)
    render(<ProposedDefinition offered={card} answer={async () => {}} />)
    expect(document.querySelector("[data-rights-removed]")?.textContent).toBe("Retire : docs/get, l’outil natif read")
  })

  it("says what fetch makes of an HTML page", () => {
    const card = cardOf(["native:fetch"])
    card.change!.definition = JSON.stringify({ persona: "budget", steps: [{ ...read, tool: { ...read.tool, native: "fetch", arguments: { url: "'https://example.org'" } } }] })
    render(<ProposedDefinition offered={card} answer={async () => {}} />)
    expect(screen.getByRole("region", { name: "Textes lus par des outils" }).textContent).toContain("Une page HTML arrive en Markdown, ou en texte simple après une note")
  })

  it("says a local server needs a rule naming it, on a tool step and on an agent step", () => {
    const words = "Une adresse de votre réseau ou de cette machine n’est lue que si une règle écrite nomme exactement cet hôte"
    const card = cardOf(["native:fetch"])
    const fetching = { ...read, tool: { ...read.tool, native: "fetch", arguments: { url: "'https://example.org'" } } }
    const agent = { id: "a", agent: { goal: "g", arguments: {}, tools: ["fetch"], max_turns: 2, max_output_tokens: 10, timeout_s: 5 } }
    for (const [steps, name] of [[[fetching], "Textes lus par des outils"], [[agent], "Questions posées au persona"]] as const) {
      card.change!.definition = JSON.stringify({ persona: "budget", steps })
      render(<ProposedDefinition offered={card} answer={async () => {}} />)
      expect(screen.getByRole("region", { name }).textContent).toContain(words)
      cleanup()
    }
  })

  it("names in a run the rule a refused address needs", () => {
    const node = { id: "page", kind: "tool", label: "outil natif fetch" }
    const graph: WorkflowGraph = { nodes: [node], edges: [] }
    const workflow: WorkflowDetail = { id: "lire", state: "enabled", mode: "parallel", active_version: 1, subscriptions: [], failure_streak: 0, outputs: [], graph }
    const run: RunDetail = { id: "r", workflow_id: "lire", definition_version: 1, state: "failed", event_kind: "owner.note@1", path: [], truncated: false, outputs: [],
      effects: [{ node_id: "page", iteration: 0, attempt: 0, class: "read", state: "refused", needed_rule: "http://192.168.1.10:8123/*" }] }
    expect(nodeRunStatus(node, runTrace(graph, workflow, run), run)).toBe("Adresse refusée : il faut une règle écrite « fetch http://192.168.1.10:8123/* »")
  })

  it("shows in a run that the text was cut", () => {
    const node = { id: "page", kind: "tool", label: "outil natif read" }
    const graph: WorkflowGraph = { nodes: [node], edges: [] }
    const workflow: WorkflowDetail = { id: "lire", state: "enabled", mode: "parallel", active_version: 1, subscriptions: [], failure_streak: 0, outputs: [], graph }
    const status = (text_truncated?: boolean) => {
      const run: RunDetail = { id: "r", workflow_id: "lire", definition_version: 1, state: "succeeded", event_kind: "owner.note@1", path: [{ node_id: "page", iteration: 0 }],
        truncated: false, outputs: [], effects: [{ node_id: "page", iteration: 0, attempt: 0, class: "read", state: "sent", text_truncated }] }
      return nodeRunStatus(node, runTrace(graph, workflow, run), run)
    }
    expect(status(true)).toBe("Appel envoyé, texte coupé à la taille déclarée")
    expect(status()).toBe("Appel envoyé, résultat enregistré")
  })

  it("names a call and a schedule step on the canvas", () => {
    expect(kindOf("call").label).not.toBe("Étape")
    expect(kindOf("call").idle).toContain("workflow")
    expect(kindOf("schedule").idle).toBe("Attend une date")
  })

  it("names a native tool and its text failures on the canvas and in a run", () => {
    const node = { id: "page", kind: "tool", label: "outil natif read" }
    expect([kindOf("tool", read).label, nodeDescription(node, read)]).toEqual(["Outil natif", "outil natif read"])
    expect([kindOf("tool", mcp).label, nodeDescription({ ...node, label: "outil docs/get" }, mcp)]).toEqual(["Outil MCP", "outil docs/get"])
    const graph: WorkflowGraph = { nodes: [node], edges: [] }
    const workflow: WorkflowDetail = { id: "lire", state: "enabled", mode: "parallel", active_version: 1, subscriptions: [], failure_streak: 0, outputs: [], graph }
    const status = (failure: string) => {
      const run: RunDetail = { id: "r", workflow_id: "lire", definition_version: 1, state: "failed", event_kind: "owner.note@1",
        path: [{ node_id: "page", iteration: 0, failure }], truncated: false, outputs: [], effects: [] }
      return nodeRunStatus(node, runTrace(graph, workflow, run), run)
    }
    expect(status("tool_text_too_long")).toBe("Échec : Texte de l’outil plus long que la limite de l’étape")
    expect(status("tool_text_missing")).toBe("Échec : L’outil a répondu sans texte")
  })
})

describe("the right to use an extension", () => {
  it("is said by the action and the extension, never by its stored name", () => {
    expect(toolWords("extension:watch/add")).toBe("l’action add de l’extension watch")
    expect(toolWords("mcp:extension:watch/add")).toBe("l’action add de l’extension watch")
    expect(toolWords("docs/get")).toBe("docs/get")
  })
})
