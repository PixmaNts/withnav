// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { activatable, cronSchedule, listWorkflows, type RunQuestion, type GraphNode, type WorkflowItem } from "./api"
import { readDefinitions, parseDefinition } from "./definition"
import { acceptedDefinition, ProposedDefinition } from "./proposed-definition"
import { nodeDescription, nodeRunStatus } from "./workflow-canvas"
import { CronStatus, inZone } from "./workflows"
import type { Offered } from "./definition"

// A workflow woken on a schedule: one subscription with the five fields, a zone and a catch-up policy.
const schedule = { event: "clock.cron@1", expression: "0 14 * * *", timezone: "Europe/Paris", catch_up: "all" }
const definition = {
  lang: 1, kind: "workflow", id: "daily", persona: "coordinator", mode: "parallel", sensitivity: "private", inputs: [],
  subscribe: [schedule], limits: { allowance_s: 60 },
  outputs: { done: { type: "boolean" } }, steps: [{ id: "mark", output: { done: "True" } }],
}
const runQuestionOf = (body: object, state = "pending"): RunQuestion & Offered => ({
  id: "proposal-cron", state, subject: { kind: "change" },
  request: { target: { kind: "workflow", id: "daily" }, base_hash: null, proposed_hash: "a".repeat(64), rights_delta: { added: [], removed: [] } },
  options: ["approve"], binding: "b".repeat(64), created_at: "2026-12-12T21:00:00Z", expires_at: "2099-12-12T21:00:00Z",
  change: { target_kind: "workflow", target_id: "daily", version: 1, proposed_hash: "a".repeat(64), rights_delta: { added: [], removed: [] },
    affected_readers: [], sentence: "Chaque jour à 14:00 (Europe/Paris) : écrit done = True.", definition: JSON.stringify(body, null, 2) },
})
const cron = (extra: Partial<NonNullable<WorkflowItem["cron"]>> = {}): NonNullable<WorkflowItem["cron"]> => ({
  expression: "0 14 * * *", timezone: "Europe/Paris", catch_up: "once", schedule: "chaque jour à 14:00", state: "scheduled", waiting: 0,
  next: "2026-12-16T13:00:00Z", ...extra,
})
const item = (wake: WorkflowItem["cron"], state = "enabled"): WorkflowItem => ({
  id: "daily", state, mode: "parallel", active_version: 1, subscriptions: [{ kind: "clock.cron", version: 1 }], failure_streak: 0, cron: wake,
})

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("a recurring workflow, before activation", () => {
  it("reads the schedule as written, and says when it cannot", () => {
    expect(cronSchedule(parseDefinition(JSON.stringify(definition)))).toEqual({ expression: "0 14 * * *", timezone: "Europe/Paris", catch_up: "all" })
    expect(cronSchedule(parseDefinition(JSON.stringify({ ...definition, subscribe: [{ ...schedule, catch_up: undefined }] })))?.catch_up).toBe("once")
    expect(cronSchedule(parseDefinition(JSON.stringify({ ...definition, subscribe: [{ event: "owner.note@1" }] })))).toBeUndefined()
    expect(cronSchedule(parseDefinition(JSON.stringify({ ...definition, subscribe: [{ event: "clock.cron@1" }] })))).toBeNull()
    expect(cronSchedule(parseDefinition(JSON.stringify({ ...definition, subscribe: [schedule, { event: "owner.note@1" }] })))).toBeNull()
  })

  it("shows the schedule, the zone and the catch-up on the proposal, and activates it", () => {
    const answer = vi.fn(async () => {})
    const proposal = runQuestionOf(definition)
    expect(activatable(readDefinitions(proposal))).toBe(true)
    render(<ProposedDefinition offered={proposal} answer={answer} />)
    const section = screen.getByRole("region", { name: "Départ récurrent" })
    expect(section.querySelector("[data-cron-expression]")!.textContent).toBe("0 14 * * *")
    expect(section.querySelector("[data-cron-timezone]")!.textContent).toBe("Europe/Paris")
    expect(section.querySelector("[data-cron-catch-up]")!.textContent).toContain("jusqu’à 24")
    expect(section.textContent).toContain("un redémarrage ne la rejoue pas")
    fireEvent.click(screen.getByRole("button", { name: "Activer daily version 1" }))
    expect(answer).toHaveBeenCalledWith("accept")
  })

  it("never activates a schedule it cannot read", () => {
    const proposal = runQuestionOf({ ...definition, subscribe: [{ event: "clock.cron@1", expression: "" }] })
    expect(activatable(readDefinitions(proposal))).toBe(false)
    render(<ProposedDefinition offered={proposal} answer={async () => {}} />)
    expect(document.querySelector('[data-cron-check="unreadable"]')).toBeTruthy()
    expect(screen.queryByRole("button", { name: /^Activer/ })).toBeNull()
  })

  it("says what the approved workflow will do instead of « aucune exécution automatique »", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(runQuestionOf(definition, "approved")), { status: 200, headers: { "content-type": "application/json" } })))
    const outcome = acceptedDefinition(runQuestionOf(definition).change!)
    expect(outcome?.text).toBe("« daily » version 1 est activé : il tournera à chaque occurrence de « 0 14 * * * » (Europe/Paris).")
  })
})

describe("a recurring workflow after activation", () => {
  it("reads the engine's schedule state from the workflow list", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ items: [
      { ...item(undefined), cron: { ...cron(), last: "2026-12-15T13:00:00Z", last_run_id: "cron:daily:1:1", last_run_state: "succeeded" } },
      { ...item(undefined), id: "note", subscriptions: [{ kind: "owner.note", version: 1 }] },
    ], watermark: 0 }), { status: 200, headers: { "content-type": "application/json" } })))
    const [recurring, note] = await listWorkflows()
    expect(recurring.cron).toEqual({ ...cron(), last: "2026-12-15T13:00:00Z", last_run_id: "cron:daily:1:1", last_run_state: "succeeded" })
    expect(note.cron).toBeUndefined()
  })

  it("says the schedule in plain French, its zone, its next occurrence in that zone and the catch-up", () => {
    render(<CronStatus workflow={item(cron())} show={() => {}} />)
    const block = document.querySelector<HTMLElement>('[data-cron-state="scheduled"]')!
    expect(block.querySelector("[data-cron-schedule]")!.textContent).toBe("chaque jour à 14:00")
    expect(block.querySelector("[data-cron-timezone]")!.textContent).toBe("Europe/Paris")
    expect(block.querySelector("[data-cron-next]")!.textContent).toContain("14:00")
    expect(block.querySelector("[data-cron-next] time")!.getAttribute("datetime")).toBe("2026-12-16T13:00:00Z")
    expect(block.querySelector("[data-cron-catch-up]")!.textContent).toContain("Rien en attente")
    expect(block.querySelector("[data-cron-catch-up]")!.textContent).toContain("une seule exécution part à son retour")
  })

  it("says how many occurrences wait while the workflow is held", () => {
    render(<CronStatus workflow={item(cron({ state: "due", waiting: 2, catch_up: "skip" }), "disabled")} show={() => {}} />)
    const block = document.querySelector<HTMLElement>('[data-cron-state="due"]')!
    expect(block.textContent).toContain("2 occurrence(s) en attente")
    expect(block.textContent).toContain("ignorées")
  })

  it("links the last occurrence to its run and shows the run's state", () => {
    const show = vi.fn()
    render(<CronStatus workflow={item(cron({ last: "2026-12-15T13:00:00Z", last_run_id: "run-1", last_run_state: "failed" }))} show={show} />)
    const block = document.querySelector<HTMLElement>("[data-cron-last]")!
    expect(block.textContent).toContain("Échouée")
    fireEvent.click(block.querySelector('[data-action="cron-run"]')!)
    expect(show).toHaveBeenCalledWith("run-1")
  })

  it("reads an instant in the schedule's zone, summer and winter", () => {
    expect(inZone("2026-12-16T13:00:00Z", "Europe/Paris")).toContain("14:00")
    expect(inZone("2026-07-16T12:00:00Z", "Europe/Paris")).toContain("14:00")
    expect(inZone("not an instant", "Europe/Paris")).toBe("not an instant")
  })

  it("describes the recurring trigger node", () => {
    const trigger: GraphNode = { id: "event", kind: "trigger", label: "clock.cron@1 : chaque jour à 14:00 (Europe/Paris)" }
    expect(nodeDescription(trigger, undefined)).toBe("Horloge : une exécution à chaque occurrence de la planification")
    const run = { id: "r", workflow_id: "daily", definition_version: 1, state: "succeeded", event_kind: "clock.cron@1", path: [], truncated: false, outputs: [], effects: [] }
    expect(nodeRunStatus(trigger, { reached: new Set(["event"]), wires: new Set(), stopped: undefined, branches: new Map() }, run)).toBe("Occurrence atteinte")
  })
})
