// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { activatable, callableContract, type RunQuestion } from "./api"
import { readDefinitions, parseDefinition } from "./definition"
import { ProposedDefinition } from "./proposed-definition"
import { CALLABLE_LIMITS } from "./workflow-callable"
import type { Offered } from "./definition"

const callable = {
  description: "Classe un document et renvoie sa décision.",
  input: {
    type: "object",
    properties: {
      reference: { type: "string" },
      lines: { type: "array", items: { type: "string" } },
    },
    required: ["reference"],
  },
  allow: ["coordinator", "budget"],
  pin: ["coordinator"],
}

const lookup = {
  id: "lookup",
  tool: { server: "fixture", name: "lookup", arguments: { value: "event.payload.reference" }, result: { matched: { type: "boolean" } } },
}

const definition = (callableValue: unknown = callable, extra: Record<string, unknown> = {}) => ({
  lang: 1, kind: "workflow", id: "classeur", persona: "budget", mode: "parallel", sensitivity: "private", inputs: [],
  subscribe: [], limits: { allowance_s: 60 }, outputs: { matched: { type: "boolean" } },
  steps: [{ id: "yes", output: { matched: "True" } }],
  callable: callableValue,
  ...extra,
})

const withoutCallable = () => {
  const { callable: _omit, ...plain } = definition()
  return plain
}

const proposal = (
  proposed: unknown,
  base: unknown | undefined,
  delta: { added: string[]; removed: string[] },
): RunQuestion & Offered => ({
  id: "proposal-callable", state: "pending", subject: { kind: "change" },
  request: { target: { kind: "workflow", id: "classeur" }, base_hash: base ? "a".repeat(64) : null, proposed_hash: "b".repeat(64), rights_delta: delta },
  options: ["approve"], binding: "e".repeat(64), created_at: "2026-12-20T19:00:00Z", expires_at: "2099-12-20T20:00:00Z",
  change: {
    target_kind: "workflow", target_id: "classeur", version: base ? 2 : 1, base_version: base ? 1 : undefined,
    proposed_hash: "b".repeat(64), rights_delta: delta, affected_readers: [],
    sentence: "Appelable par coordinator, budget (épinglé pour coordinator) : écrit matched = True.",
    definition: JSON.stringify(proposed, null, 2),
    base_definition: base ? JSON.stringify(base, null, 2) : undefined,
  },
})

const newProposal = () => proposal(definition(), undefined, { added: ["execute:budget", "execute:coordinator"], removed: [] })

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("a callable workflow contract", () => {
  it("reads the declared surface and rejects malformed or inconsistent declarations", () => {
    expect(callableContract(parseDefinition(JSON.stringify(definition())))).toMatchObject({
      description: "Classe un document et renvoie sa décision.",
      allow: ["coordinator", "budget"],
      pin: ["coordinator"],
      input: [
        { name: "reference", type: "string", optional: false },
        { name: "lines", type: "liste de string", optional: true },
      ],
    })
    expect(callableContract(parseDefinition(JSON.stringify(withoutCallable())))).toBeUndefined()
    const withCallable = (value: unknown) => callableContract(parseDefinition(JSON.stringify(definition(value))))
    expect(withCallable({ ...callable, pin: ["ops"] })).toBeNull()
    expect(withCallable({ ...callable, allow: ["coordinator", "coordinator"] })).toBeNull()
    expect(withCallable({ ...callable, extra: true })).toBeNull()
    expect(withCallable({ ...callable, input: { type: "string" } })).toBeNull()
    expect(callableContract(parseDefinition("not json"))).toBeNull()
  })

  it("shows the callable surface and personas before activation, with the pending-call limit", () => {
    const answer = vi.fn(async () => {})
    const subject = newProposal()
    expect(activatable(readDefinitions(subject))).toBe(true)
    render(<ProposedDefinition offered={subject} answer={answer} />)
    expect(screen.getByText("Outil appelable")).toBeTruthy()
    expect(screen.getByText(CALLABLE_LIMITS)).toBeTruthy()
    expect(document.querySelector('[data-callable-description]')?.textContent).toContain("Classe un document")
    expect(document.querySelector('[data-callable-input]')?.textContent).toContain("reference (string)")
    expect(document.querySelector('[data-callable-input]')?.textContent).toContain("lines (liste de string, facultatif)")
    expect(document.querySelector('[data-callable-allow]')?.textContent).toContain("coordinator, budget")
    expect(document.querySelector('[data-callable-pin]')?.textContent).toContain("coordinator")
    // Activation exposes the workflow to the model: a pinned persona gets it as a tool, the others find it by search.
    const limits = document.querySelector('[data-callable-limits]')?.textContent ?? ""
    expect(limits).toContain("outil direct")
    expect(limits).toContain("workflow_search")
    expect(limits).toContain("Épingler ne donne aucun droit d’exécuter")
    expect(limits).not.toContain("pas encore disponible")
    fireEvent.click(screen.getByRole("button", { name: "Activer classeur version 1" }))
    expect(answer).toHaveBeenCalledWith("accept")
  })

  it("shows persona additions and removals against the base version and a removed contract", () => {
    const base = definition({ ...callable, allow: ["coordinator", "ops"], pin: ["ops"] })
    const modified = definition({ ...callable, allow: ["coordinator", "budget"], pin: ["coordinator"] })
    const modifiedProposal = proposal(modified, base, { added: ["execute:budget"], removed: ["execute:ops"] })
    expect(activatable(readDefinitions(modifiedProposal))).toBe(true)
    render(<ProposedDefinition offered={modifiedProposal} answer={async () => {}} />)
    const changes = document.querySelector('[data-callable-changes]')?.textContent ?? ""
    expect(changes).toContain("ajoute l’exécution pour budget")
    expect(changes).toContain("retire l’exécution pour ops")
    expect(changes).toContain("épingle coordinator")
    expect(changes).toContain("désépingle ops")

    cleanup()
    const removed = proposal(
      withoutCallable(),
      definition(),
      { added: [], removed: ["execute:budget", "execute:coordinator"] },
    )
    expect(activatable(readDefinitions(removed))).toBe(true)
    render(<ProposedDefinition offered={removed} answer={async () => {}} />)
    expect(screen.getByText("Outil appelable retiré")).toBeTruthy()
    const removal = document.querySelector('[data-callable-changes]')?.textContent ?? ""
    expect(removal).toContain("retire l’exécution pour coordinator, budget")
  })

  it("refuses activation when the callable declaration cannot be read", () => {
    const inconsistent = proposal(
      definition({ ...callable, allow: ["coordinator"], pin: ["budget"] }),
      undefined,
      { added: ["execute:coordinator"], removed: [] },
    )
    expect(callableContract(parseDefinition(inconsistent.change!.definition))).toBeNull()
    expect(activatable(readDefinitions(inconsistent))).toBe(false)
    render(<ProposedDefinition offered={inconsistent} answer={async () => {}} />)
    expect(document.querySelector('[data-callable-check="unreadable"]')).toBeTruthy()
  })

  it("accepts callable execution rights beside MCP rights and shows both", () => {
    const withTool = definition(callable, {
      steps: [lookup, { id: "yes", output: { matched: "True" } }],
    })
    const subject = proposal(withTool, undefined, {
      added: ["execute:budget", "execute:coordinator", "mcp:fixture/lookup"],
      removed: [],
    })
    expect(activatable(readDefinitions(subject))).toBe(true)
    render(<ProposedDefinition offered={subject} answer={async () => {}} />)
    expect(document.querySelector('[data-section="proposal-mcp-calls"]')).toBeTruthy()
    expect(document.querySelector('[data-section="proposal-callable"]')).toBeTruthy()
  })
})
