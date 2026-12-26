// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { activatable, rightsCheck, type EngineCard } from "./api"
import { cardDefinitions } from "./definition"
import { CardView, definitionDiff } from "./cards"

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
const modificationCard = (definition: unknown = newDefinition, delta = { added: [], removed: ["mcp:fixture/lookup"] }): EngineCard => ({
  id: "card-mod", state: "pending", subject: { kind: "change", change_id: "change-mod" },
  request: { target: { kind: "workflow", id: "fixture-note" }, base_hash: "a".repeat(64), proposed_hash: "b".repeat(64), rights_delta: delta },
  options: ["approve"], urgent: false, binding: "e".repeat(64), created_at: "2026-12-12T19:00:00Z", expires_at: "2099-12-12T20:00:00Z",
  change: {
    target_kind: "workflow", target_id: "fixture-note", version: 2, base_version: 1,
    proposed_hash: "b".repeat(64), rights_delta: delta, affected_readers: [],
    sentence: "Quand une note arrive : écrit matched = False.", definition: JSON.stringify(definition, null, 2),
    base_definition: JSON.stringify(baseDefinition, null, 2),
  },
})

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("a modification card", () => {
  it("verifies removed rights against the base definition and allows activation", () => {
    const card = modificationCard()
    const check = rightsCheck(cardDefinitions(card))
    expect(check.kind).toBe("tools")
    expect(check.kind === "tools" && [check.persona, check.calls.length, check.removed]).toEqual(["coordinator", 0, ["mcp:fixture/lookup"]])
    expect(activatable(cardDefinitions(card))).toBe(true)
    expect(activatable(cardDefinitions(modificationCard(newDefinition, { added: [], removed: [] })))).toBe(false)
  })

  it("shows the base version, a line diff and the removed right before activation", () => {
    const answer = vi.fn(async () => {})
    render(<CardView card={modificationCard()} onAnswer={answer} />)
    expect(screen.getByText("modification de fixture-note · version 2 (remplace la version 1)")).toBeTruthy()
    expect(document.querySelector('[data-diff="remove"]')).toBeTruthy()
    expect(document.querySelector('[data-diff="add"]')).toBeTruthy()
    expect(document.querySelector('[data-rights-removed]')?.textContent).toBe("Retire : fixture/lookup")
    expect(screen.getByText("Droits demandés : retire mcp:fixture/lookup")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Activer fixture-note version 2" }))
    expect(answer).toHaveBeenCalledWith(expect.objectContaining({ id: "card-mod" }), "approve")
  })

  it("keeps common lines as context in a diff", () => {
    const lines = definitionDiff("a\nb\nc\nd", "a\nB\nc\nd")
    expect(lines.map((line) => `${line.kind}:${line.text}`)).toEqual(["same:a", "remove:b", "add:B", "same:c", "same:d"])
  })
})
