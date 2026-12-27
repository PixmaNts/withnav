// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import type { RunQuestion } from "./api"
import { readDefinitions } from "./definition"
import { ProposedDefinition, definitionDiff } from "./proposed-definition"
import type { Offered } from "./definition"

const lookup = { id: "lookup", tool: { server: "fixture", name: "lookup", arguments: { value: "event.payload.reference" }, result: { matched: { type: "boolean" } } } }
const baseDefinition = {
  lang: 1, kind: "workflow", id: "fixture-note", persona: "coordinator", mode: "parallel", sensitivity: "private", inputs: [],
  subscribe: [{ event: "owner.note@1" }], limits: { allowance_s: 60 },
  outputs: { matched: { type: "boolean" } },
  steps: [lookup, { id: "yes", output: { matched: "True" } }],
}
const newDefinition = {
  ...baseDefinition,
  steps: [{ id: "yes", output: { matched: "False" } }],
}
const modificationProposal = (definition: unknown = newDefinition, delta = { added: [], removed: ["mcp:fixture/lookup"] }): RunQuestion & Offered => ({
  id: "proposal-mod", state: "pending", subject: { kind: "change" },
  request: { target: { kind: "workflow", id: "fixture-note" }, base_hash: "a".repeat(64), proposed_hash: "b".repeat(64), rights_delta: delta },
  options: ["approve"], binding: "e".repeat(64), created_at: "2026-12-12T19:00:00Z", expires_at: "2099-12-12T20:00:00Z",
  change: {
    target_kind: "workflow", target_id: "fixture-note", version: 2, base_version: 1,
    proposed_hash: "b".repeat(64), rights_delta: delta, affected_readers: [],
    sentence: "Quand une note arrive : écrit matched = False.", definition: JSON.stringify(definition, null, 2),
    base_definition: JSON.stringify(baseDefinition, null, 2),
  },
})

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("a modification proposal", () => {
  it("shows the base version, a line diff and the removed right before activation", () => {
    const answer = vi.fn(async () => {})
    render(<ProposedDefinition offered={modificationProposal()} answer={answer} />)
    expect(screen.getByText("modification de fixture-note · version 2 (remplace la version 1)")).toBeTruthy()
    expect(document.querySelector('[data-diff="remove"]')).toBeTruthy()
    expect(document.querySelector('[data-diff="add"]')).toBeTruthy()
    expect(document.querySelector('[data-rights-removed]')?.textContent).toBe("Retire : fixture/lookup")
    expect(screen.getByText("Droits demandés : retire mcp:fixture/lookup")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Activer fixture-note version 2" }))
    expect(answer).toHaveBeenCalledWith("accept")
  })

  it("keeps common lines as context in a diff", () => {
    const lines = definitionDiff("a\nb\nc\nd", "a\nB\nc\nd")
    expect(lines.map((line) => `${line.kind}:${line.text}`)).toEqual(["same:a", "remove:b", "add:B", "same:c", "same:d"])
  })
})
