// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import type { EngineCard } from "./api"
import { CardView } from "./cards"

const baseDefinition = {
  lang: 1, kind: "workflow", id: "notes", persona: "coordinator", mode: "parallel", sensitivity: "private", inputs: [],
  subscribe: [{ event: "owner.note@1" }], limits: { allowance_s: 60 },
  outputs: { saved: { type: "string" } }, steps: [{ id: "out", output: { saved: "'v1'" } }],
}
const candidate = {
  ...baseDefinition,
  steps: [
    { id: "made", task: { create: { assignee: "owner", title: "event.payload.text", category: "notes", data: {} } } },
    { id: "out", output: { saved: "'v2'" } },
  ],
}

function modificationCard(
  definition: object = candidate,
  base: object = baseDefinition,
  binding = "c".repeat(64),
): EngineCard {
  return {
    id: "card-notes", state: "pending", subject: { kind: "change", change_id: "change-notes" },
    request: { target: { kind: "workflow", id: "notes" }, base_hash: "a".repeat(64), proposed_hash: "b".repeat(64), rights_delta: { added: [], removed: [] } },
    options: ["approve"], urgent: false, binding, created_at: "2026-12-12T19:00:00Z", expires_at: "2099-12-12T20:00:00Z",
    change: {
      target_kind: "workflow", target_id: "notes", version: 2, base_version: 1,
      proposed_hash: "b".repeat(64), rights_delta: { added: [], removed: [] }, affected_readers: [],
      sentence: "Quand une note arrive : écrit saved = v2.", definition: JSON.stringify(definition, null, 2),
      base_definition: JSON.stringify(base, null, 2),
    },
  }
}

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": status >= 400 ? "application/problem+json" : "application/json" } })

const report = (overrides: object = {}) => ({
  card_id: "card-notes", binding: "c".repeat(64), workflow: "notes", base_version: 1, base_hash: "a".repeat(64),
  proposed_version: 2, proposed_hash: "b".repeat(64), snapshot_at: "2026-12-09T10:00:00Z",
  history_truncated: false, partial: false, truncated: false,
  events: [
    {
      admission_sequence: 4, occurred: "2026-12-09T08:30:00Z", kind: "owner.note", outcome: { state: "completed" },
      outputs: [{ name: "saved", value: "v2" }], tasks: [{ id: "run:4:notes:made:0", action: "created", state: "todo" }],
      seen: [{ set: "notes", mode: "check", result: false }], truncated: false,
    },
    {
      admission_sequence: 5, occurred: "2026-12-09T09:30:00Z", kind: "owner.note", outcome: { state: "partial", step: "shape", reason: "tool" },
      outputs: [], tasks: [], seen: [], truncated: false,
    },
  ],
  ...overrides,
})

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("prévisualisation d’une modification de workflow", () => {
  it("affiche le panneau, chaque événement dans l’ordre et les effets, sans bloquer l’approbation", async () => {
    const calls: { url: string; method: string; body: unknown }[] = []
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      calls.push({ url: String(input), method: init?.method ?? "GET", body: init?.body ? JSON.parse(String(init.body)) : undefined })
      return json(report())
    }))
    const answer = vi.fn(async () => {})
    render(<CardView card={modificationCard()} onAnswer={answer} />)
    fireEvent.click(screen.getByRole("button", { name: "Prévisualiser sur les derniers événements" }))
    await waitFor(() => expect(screen.getByText(/Simulé sur l'état du/)).toBeTruthy())
    expect(calls).toEqual([{ url: "/api/v1/cards/card-notes/preview", method: "POST", body: { binding: "c".repeat(64) } }])
    const events = [...document.querySelectorAll("[data-preview-event]")]
    expect(events.map((node) => node.getAttribute("data-preview-event"))).toEqual(["4", "5"])
    expect(events[0].textContent).toContain("créerait la tâche")
    expect(events[0].textContent).toContain("saved =")
    expect(events[1].textContent).toContain("s'arrêterait avant : outil (non simulé)")
    expect(document.body.textContent).not.toContain("Rejoue les événements passés pour tester les actions, pas le nouvel horaire / déclencheur")
    fireEvent.click(screen.getByRole("button", { name: "Activer notes version 2" }))
    expect(answer).toHaveBeenCalledWith(expect.objectContaining({ id: "card-notes" }), "approve")
  })

  it("garde l’ordre du rapport pour les événements prévisualisés", async () => {
    const events = [
      { admission_sequence: 9, occurred: "2026-12-09T09:30:00Z", kind: "owner.note", outcome: { state: "completed" }, outputs: [], tasks: [], seen: [], truncated: false },
      { admission_sequence: 4, occurred: "2026-12-09T08:30:00Z", kind: "owner.note", outcome: { state: "completed" }, outputs: [], tasks: [], seen: [], truncated: false },
      { admission_sequence: 7, occurred: "2026-12-09T09:00:00Z", kind: "owner.note", outcome: { state: "completed" }, outputs: [], tasks: [], seen: [], truncated: false },
    ]
    vi.stubGlobal("fetch", vi.fn(async () => json(report({ events }))))
    render(<CardView card={modificationCard()} onAnswer={async () => {}} />)
    fireEvent.click(screen.getByRole("button", { name: "Prévisualiser sur les derniers événements" }))
    await waitFor(() => expect(document.querySelector("[data-preview-panel]")).toBeTruthy())
    const rendered = [...document.querySelectorAll("[data-preview-event]")]
    expect(rendered.map((node) => node.getAttribute("data-preview-event"))).toEqual(["9", "4", "7"])
  })

  it("annonce pour un déclencheur clock que seules les actions sont rejouées", async () => {
    const clockBase = { ...baseDefinition, subscribe: [{ event: "clock.cron@1", expression: "0 8 * * *", timezone: "Europe/Paris", catch_up: "once" }] }
    const clockCandidate = { ...candidate, subscribe: [{ event: "clock.cron@1", expression: "0 9 * * *", timezone: "Europe/Paris", catch_up: "once" }] }
    vi.stubGlobal("fetch", vi.fn(async () => json(report({ events: [] }))))
    render(<CardView card={modificationCard(clockCandidate, clockBase)} onAnswer={async () => {}} />)
    fireEvent.click(screen.getByRole("button", { name: "Prévisualiser sur les derniers événements" }))
    await waitFor(() => expect(document.querySelector("[data-preview-actions-only]")).toBeTruthy())
    expect(document.body.textContent).toContain("Rejoue les événements passés pour tester les actions, pas le nouvel horaire / déclencheur")
  })

  it("laisse Activer et Refuser disponibles pendant et après une prévisualisation", async () => {
    let release: ((response: Response) => void) | null = null
    vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>((resolve) => { release = resolve })))
    const answer = vi.fn(async () => {})
    render(<CardView card={modificationCard()} onAnswer={answer} />)
    const activate = screen.getByRole("button", { name: "Activer notes version 2" }) as HTMLButtonElement
    const refuse = screen.getByRole("button", { name: "Refuser notes version 2" }) as HTMLButtonElement
    fireEvent.click(screen.getByRole("button", { name: "Prévisualiser sur les derniers événements" }))
    expect(activate.disabled).toBe(false)
    expect(refuse.disabled).toBe(false)
    release!(json(report()))
    await waitFor(() => expect(document.querySelector("[data-preview-panel]")).toBeTruthy())
    expect(activate.disabled).toBe(false)
    expect(refuse.disabled).toBe(false)
    fireEvent.click(activate)
    expect(answer).toHaveBeenCalledWith(expect.objectContaining({ id: "card-notes" }), "approve")
  })

  it("retire le panneau affiché quand le binding change", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(report())))
    const { rerender } = render(<CardView card={modificationCard()} onAnswer={async () => {}} />)
    fireEvent.click(screen.getByRole("button", { name: "Prévisualiser sur les derniers événements" }))
    await waitFor(() => expect(document.querySelector("[data-preview-panel]")).toBeTruthy())
    rerender(<CardView card={modificationCard(candidate, baseDefinition, "d".repeat(64))} onAnswer={async () => {}} />)
    expect(document.querySelector("[data-preview-panel]")).toBeNull()
    expect(screen.queryByText(/Simulé sur l'état du/)).toBeNull()
  })

  it("dit qu’aucun événement passé n’existe, nomme les données indisponibles et marque les résultats tronqués", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(report({ events: [] }))))
    render(<CardView card={modificationCard()} onAnswer={async () => {}} />)
    fireEvent.click(screen.getByRole("button", { name: "Prévisualiser sur les derniers événements" }))
    await waitFor(() => expect(document.body.textContent).toContain("Aucun événement passé pour ce déclencheur"))
    cleanup()

    vi.stubGlobal("fetch", vi.fn(async () => json({ status: 422, code: "input_unavailable", errors: [{ code: "missing_payload", path: "events", message: "gone" }] }, 422)))
    render(<CardView card={modificationCard()} onAnswer={async () => {}} />)
    fireEvent.click(screen.getByRole("button", { name: "Prévisualiser sur les derniers événements" }))
    await waitFor(() => expect(document.body.textContent).toContain("données indisponibles"))
    cleanup()

    vi.stubGlobal("fetch", vi.fn(async () => json(report({ truncated: true }))))
    render(<CardView card={modificationCard()} onAnswer={async () => {}} />)
    fireEvent.click(screen.getByRole("button", { name: "Prévisualiser sur les derniers événements" }))
    await waitFor(() => expect(document.body.textContent).toContain("résultats tronqués"))
  })

  it("dit quand l’événement poserait une question ou échouerait", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(report({
      partial: true,
      events: [
        { admission_sequence: 7, occurred: "2026-12-09T08:30:00Z", kind: "owner.note", outcome: { state: "would_ask", step: "confirm", options: ["yes", "no"] }, outputs: [], tasks: [], seen: [], truncated: false },
        { admission_sequence: 8, occurred: "2026-12-09T09:30:00Z", kind: "owner.note", outcome: { state: "failed", step: "found", code: "task_not_found" }, outputs: [], tasks: [], seen: [], truncated: false },
      ],
    }))))
    render(<CardView card={modificationCard()} onAnswer={async () => {}} />)
    fireEvent.click(screen.getByRole("button", { name: "Prévisualiser sur les derniers événements" }))
    await waitFor(() => expect(document.body.textContent).toContain("poserait la question : yes, no"))
    expect(document.body.textContent).toContain("échouerait")
    expect(document.body.textContent).toContain("task_not_found")
  })

  it("signale un déclencheur horaire ou modifié : on rejoue les actions, pas le nouvel horaire", async () => {
    const clockBase = { ...baseDefinition, subscribe: [{ event: "clock.cron@1", expression: "0 8 * * *", timezone: "Europe/Paris", catch_up: "once" }] }
    const clockCandidate = { ...candidate, subscribe: [{ event: "clock.cron@1", expression: "0 9 * * *", timezone: "Europe/Paris", catch_up: "once" }] }
    vi.stubGlobal("fetch", vi.fn(async () => json(report({ events: [] }))))
    render(<CardView card={modificationCard(clockCandidate, clockBase)} onAnswer={async () => {}} />)
    fireEvent.click(screen.getByRole("button", { name: "Prévisualiser sur les derniers événements" }))
    await waitFor(() => expect(document.body.textContent).toContain("Rejoue les événements passés pour tester les actions, pas le nouvel horaire / déclencheur"))
    cleanup()

    const changedBase = { ...baseDefinition, subscribe: [{ event: "demo.reading@1" }] }
    render(<CardView card={modificationCard(candidate, changedBase)} onAnswer={async () => {}} />)
    fireEvent.click(screen.getByRole("button", { name: "Prévisualiser sur les derniers événements" }))
    await waitFor(() => expect(document.body.textContent).toContain("Rejoue les événements passés pour tester les actions, pas le nouvel horaire / déclencheur"))
  })

  it("efface la prévisualisation affichée quand la carte ou son binding change", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(report())))
    const { rerender } = render(<CardView card={modificationCard()} onAnswer={async () => {}} />)
    fireEvent.click(screen.getByRole("button", { name: "Prévisualiser sur les derniers événements" }))
    await waitFor(() => expect(document.querySelector("[data-preview-panel]")).toBeTruthy())
    rerender(<CardView card={modificationCard(candidate, baseDefinition, "d".repeat(64))} onAnswer={async () => {}} />)
    expect(document.querySelector("[data-preview-panel]")).toBeNull()
    expect(screen.queryByText(/Simulé sur l'état du/)).toBeNull()
  })
})
