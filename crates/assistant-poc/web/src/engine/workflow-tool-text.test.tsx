// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import { activatable, type EngineCard, type RunDetail, type WorkflowDetail } from "./api"
import { CardView } from "./cards"
import { kindOf, nodeDescription, nodeRunStatus } from "./workflow-canvas"
import { runTrace, type WorkflowGraph } from "./workflow-graph"
import { textCall } from "./workflow-tool-text"

const read = { id: "page", tool: { native: "read", arguments: { path: "'notes.md'" }, text: { max_bytes: 4000, too_long: "truncate" } } }
const mcp = { id: "help", tool: { server: "docs", name: "get", arguments: {}, text: { max_bytes: 10, too_long: "refuse" } } }
const cardOf = (added: string[]): EngineCard => {
  const delta = { added, removed: [] }
  const definition = { lang: 1, kind: "workflow", id: "lire", persona: "budget", steps: [{ id: "c", if: "True", then: [read], else: [mcp] }] }
  return {
    id: "card", state: "pending", subject: { kind: "change", change_id: "c" }, request: { rights_delta: delta }, options: ["approve"], urgent: false,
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
    render(<CardView card={cardOf(["mcp:docs/get", "native:read"])} onAnswer={async () => {}} />)
    const section = screen.getByRole("region", { name: "Textes lus par des outils" })
    expect([...section.querySelectorAll("[data-text-call]")].map((item) => item.getAttribute("data-text-call"))).toEqual(["native:read", "mcp:docs/get"])
    expect(section.textContent).toContain("read (outil natif, lecture seule)")
    expect(section.textContent).toContain("path = 'notes.md'")
    expect(section.textContent).toContain("au plus 4000 octets ; un texte plus long est coupé et page.truncated vaut vrai")
    expect(section.textContent).toContain("au plus 10 octets ; un texte plus long fait échouer l’étape")
    expect(section.textContent).toContain("reste dans le dossier de travail du persona")
  })

  it("is never approvable with rights the card does not name", () => {
    expect(activatable(cardOf([]))).toBe(false)
    expect(activatable(cardOf(["native:read"]))).toBe(false)
  })

  it("names a native tool and its text failures on the canvas and in a run", () => {
    const node = { id: "page", kind: "tool", label: "outil ?/?" }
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
