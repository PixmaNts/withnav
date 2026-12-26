// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { activatable, clockAt, listWorkflows, type EngineCard, type GraphNode, type WorkflowItem } from "./api"
import { cardDefinitions, parseDefinition } from "./definition"
import { answerAndDescribe, CardView } from "./cards"
import { nodeDescription, nodeRunStatus } from "./workflow-canvas"
import { ClockStatus } from "./workflows"

// A workflow woken once by the clock (sprint 24 contract): one subscription with an instant as written.
const AT = "2026-12-15T08:00:00+01:00"
const definition = {
  lang: 1, kind: "workflow", id: "clock-out", persona: "coordinator", mode: "parallel", sensitivity: "private", inputs: [],
  subscribe: [{ event: "clock.once@1", at: AT }], limits: { allowance_s: 60 },
  outputs: { done: { type: "boolean" } }, steps: [{ id: "mark", output: { done: "True" } }],
}
const lookup = { id: "lookup", tool: { server: "fixture", name: "lookup", arguments: { value: "'constant'" }, result: { matched: { type: "boolean" } } } }
const cardOf = (body: object, added: string[] = [], state = "pending"): EngineCard => ({
  id: "card-clock", state, subject: { kind: "change", change_id: "change-clock" },
  request: { target: { kind: "workflow", id: "clock-out" }, base_hash: null, proposed_hash: "a".repeat(64), rights_delta: { added, removed: [] } },
  options: ["approve"], urgent: false, binding: "b".repeat(64), created_at: "2026-12-12T21:00:00Z", expires_at: "2099-12-12T21:00:00Z",
  change: { target_kind: "workflow", target_id: "clock-out", version: 1, proposed_hash: "a".repeat(64), rights_delta: { added, removed: [] },
    affected_readers: [], sentence: `Une fois, à ${AT} : écrit done = True.`, definition: JSON.stringify(body, null, 2) },
})
const item = (clock: WorkflowItem["clock"], state = "enabled"): WorkflowItem => ({
  id: "clock-out", state, mode: "parallel", active_version: 1, subscriptions: [{ kind: "clock.once", version: 1 }], failure_streak: 0, clock,
})

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("a workflow started once by the clock, before activation", () => {
  it("reads the instant exactly as written, and says when it cannot", () => {
    expect(clockAt(parseDefinition(JSON.stringify(definition)))).toBe(AT)
    expect(clockAt(parseDefinition(JSON.stringify({ ...definition, subscribe: [{ event: "owner.note@1" }] })))).toBeUndefined()
    expect(clockAt(parseDefinition(JSON.stringify({ ...definition, subscribe: [{ event: "clock.once@1" }] })))).toBeNull()
  })

  it("shows the instant and its limits on the card, and activates it", () => {
    const answer = vi.fn(async () => {})
    const card = cardOf(definition)
    expect(activatable(cardDefinitions(card))).toBe(true)
    render(<CardView card={card} onAnswer={answer} />)
    const section = screen.getByRole("region", { name: "Départ à heure fixe" })
    expect(section.querySelector("[data-clock-at]")!.textContent).toBe(AT)
    expect(section.querySelector("[data-clock-at]")!.getAttribute("datetime")).toBe(AT)
    for (const words of ["Une seule exécution", "une seule fois à son retour", "Pas de récurrence", "Retirer le workflow annule cette échéance",
      "reporte le départ", "366 prochains jours"]) expect(section.textContent).toContain(words)
    expect(section.textContent).not.toContain("l’exécution peut être annulée")
    fireEvent.click(screen.getByRole("button", { name: "Activer clock-out version 1" }))
    expect(answer).toHaveBeenCalledWith(expect.objectContaining({ id: "card-clock" }), "approve")
  })

  it("keeps a clock workflow calling an MCP tool on the exact right check", () => {
    const withTool = { ...definition, steps: [lookup, ...definition.steps] }
    expect(activatable(cardDefinitions(cardOf(withTool, ["mcp:fixture/lookup"])))).toBe(true)
    expect(activatable(cardDefinitions(cardOf(withTool)))).toBe(false)
  })

  it("never activates a clock subscription without a readable instant", () => {
    const card = cardOf({ ...definition, subscribe: [{ event: "clock.once@1", at: "" }] })
    expect(activatable(cardDefinitions(card))).toBe(false)
    render(<CardView card={card} onAnswer={async () => {}} />)
    expect(document.querySelector('[data-clock-check="unreadable"]')).toBeTruthy()
    expect(screen.queryByRole("button", { name: /^Activer/ })).toBeNull()
  })

  it("says when the approved workflow will run instead of « aucune exécution automatique »", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(cardOf(definition, [], "approved")), { status: 200, headers: { "content-type": "application/json" } })))
    const outcome = await answerAndDescribe(cardOf(definition), "approve", () => {})
    expect(outcome).toEqual({ text: `« clock-out » version 1 est activé : il tournera une fois, à ${AT}.`, bad: false, workflow: "clock-out" })
  })
})

it("says that a new version of a retired workflow starts nothing", async () => {
  const retired = cardOf(definition)
  retired.change!.retired = true
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ ...retired, state: "approved" }), { status: 200, headers: { "content-type": "application/json" } })))
  const outcome = await answerAndDescribe(retired, "approve", () => {})
  expect(outcome).toMatchObject({ bad: false, workflow: "clock-out" })
  expect(outcome!.text).toContain("Le workflow reste retiré")
  expect(outcome!.text).not.toContain("est activé")
})

describe("a clock workflow after activation", () => {
  it("reads the engine's clock state from the workflow list", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ items: [
      { ...item(undefined), clock: { at: AT, state: "started", run_id: "clock:once:clock-out:1", run_state: "succeeded" } },
      { ...item(undefined), id: "note", subscriptions: [{ kind: "owner.note", version: 1 }] },
    ], watermark: 0 }), { status: 200, headers: { "content-type": "application/json" } })))
    const [clock, note] = await listWorkflows()
    expect(clock.clock).toEqual({ at: AT, state: "started", run_id: "clock:once:clock-out:1", run_state: "succeeded" })
    expect(note.clock).toBeUndefined()
  })

  it("says a scheduled start waits, without calling a disabled workflow's instant cancelled", () => {
    render(<ClockStatus workflow={item({ at: AT, state: "scheduled" }, "disabled")} show={() => {}} />)
    const line = document.querySelector<HTMLElement>('[data-clock-state="scheduled"]')!
    expect(line.querySelector("[data-clock-at]")!.textContent).toBe(AT)
    expect(line.textContent).toContain("attend sa réactivation, sans être annulé")
  })

  it("says a due start has not run yet and will run once", () => {
    render(<ClockStatus workflow={item({ at: AT, state: "due" })} show={() => {}} />)
    const line = document.querySelector<HTMLElement>('[data-clock-state="due"]')!
    expect(line.textContent).toContain("pas encore parti : il partira une seule fois")
    expect(line.querySelector('[data-action="clock-run"]')).toBeNull()
  })

  it("links a started instant to its run and shows the run's state", () => {
    const show = vi.fn()
    render(<ClockStatus workflow={item({ at: AT, state: "started", run_id: "run-1", run_state: "failed" })} show={show} />)
    const line = document.querySelector<HTMLElement>('[data-clock-state="started"]')!
    expect(line.textContent).toContain("Échouée")
    fireEvent.click(line.querySelector('[data-action="clock-run"]')!)
    expect(show).toHaveBeenCalledWith("run-1")
  })

  it("describes the clock trigger node as a one-time instant", () => {
    const trigger: GraphNode = { id: "event", kind: "trigger", label: `clock.once@1 : une fois, à ${AT}` }
    expect(nodeDescription(trigger, undefined)).toBe("Horloge : une seule exécution à cet instant")
    const run = { id: "r", workflow_id: "clock-out", definition_version: 1, state: "succeeded", event_kind: "clock.once@1", path: [], truncated: false, outputs: [], effects: [] }
    expect(nodeRunStatus(trigger, { reached: new Set(["event"]), wires: new Set(), stopped: undefined, branches: new Map() }, run)).toBe("Instant atteint")
  })
})

describe("a workflow's daily cap on the approval card", () => {
  it("shows the cap when the definition sets one and shows nothing new when absent", () => {
    const capped = { ...definition, limits: { ...definition.limits, runs_per_day: 3 } }
    render(<CardView card={cardOf(capped)} onAnswer={async () => {}} />)
    expect(document.querySelector("[data-run-cap]")!.textContent).toBe("Tourne au plus 3 exécutions par jour.")
    cleanup()
    render(<CardView card={cardOf(definition)} onAnswer={async () => {}} />)
    expect(document.querySelector("[data-run-cap]")).toBeNull()
  })
})
