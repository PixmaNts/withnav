// @vitest-environment jsdom
import { cleanup, render, screen, within } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import { activatable, taskWaits, type EngineCard } from "./api"
import { CardView } from "./cards"

const definition = {
  lang: 1, kind: "workflow", id: "wait-routes", persona: "budget", mode: "parallel", sensitivity: "private", inputs: [],
  subscribe: [{ event: "owner.note@1" }], limits: { allowance_s: 60 }, outputs: { route: { type: "string" } },
  steps: [
    { id: "open", task: { create: { assignee: "owner", title: "event.payload.text", category: "attentes", data: {},
      waiting_for: { reference: "event.payload.reference", supplier: "event.payload.supplier" } } } },
    { id: "gate", if: "True", then: [
      { id: "match", find_tasks: {
        category: "'attentes'", waiting_for: { reference: "event.payload.reference" },
        none: [{ id: "none_out", output: { route: "'none'" } }],
        one: [{ id: "one_out", output: { route: "'one'" } }],
        several: [{ id: "several_out", output: { route: "'several'" } }],
      } },
    ], else: [] },
    { id: "lookup", task: { find: { category: "'attentes'", waiting_for: { reference: "event.payload.reference" } } } },
  ],
}
const card = (body: object = definition): EngineCard => ({ id: "card", state: "pending", subject: { kind: "change" }, request: {}, options: ["approve"], urgent: false, binding: "a".repeat(64), created_at: "", expires_at: "2099-01-01T00:00:00Z", change: { target_kind: "workflow", target_id: "wait-routes", version: 1, proposed_hash: "b".repeat(64), rights_delta: { added: [], removed: [] }, affected_readers: [], sentence: "Ouvre une attente puis la retrouve", definition: JSON.stringify(body) } })

afterEach(cleanup)

describe("attentes et recherches de tâches sur la carte d’approbation", () => {
  it("lit la tâche créée en attente et les recherches imbriquées, et rend la carte activable", () => {
    const read = taskWaits(JSON.stringify(definition))!
    expect(read.creations.map(({ step, creation }) => [step, creation.waiting_for])).toEqual([
      ["open", { reference: "event.payload.reference", supplier: "event.payload.supplier" }],
    ])
    expect(read.finds.map(({ step, findTasks, find }) => [step, findTasks, find.category])).toEqual([
      ["match", true, "'attentes'"],
      ["lookup", false, "'attentes'"],
    ])
    expect(activatable(card())).toBe(true)
    expect(taskWaits("not json")).toBeNull()
    expect(taskWaits("{}")).toBeNull()
  })

  it("montre l’étape, les clés, les critères, les trois issues et la phrase sur les attentes", () => {
    render(<CardView card={card()} onAnswer={async () => {}} />)
    const section = document.querySelector<HTMLElement>('[data-section="card-waits"]')!
    expect(section.getAttribute("aria-label")).toBe("Attentes et recherches de tâches")
    expect(within(section).getByText("Attentes et recherches de tâches")).toBeTruthy()
    for (const step of ["open", "match", "lookup"]) expect(section.querySelector(`[data-wait-step="${step}"]`)).toBeTruthy()
    expect(section.textContent).toContain("La tâche est créée en attente")
    const codes = [...section.querySelectorAll("code")].map((code) => code.textContent)
    for (const code of ["event.payload.reference", "event.payload.supplier", "'attentes'"]) expect(codes).toContain(code)
    expect(section.querySelector('[data-wait-step="open"]')!.textContent).toContain("reference")
    expect(section.querySelector('[data-wait-step="open"]')!.textContent).toContain("supplier")
    expect(section.querySelector('[data-wait-step="match"]')!.textContent).toContain("Catégorie")
    expect(section.querySelector('[data-wait-step="match"]')!.textContent).toContain("Continue par « aucune »")
    expect(section.querySelector('[data-wait-step="lookup"]')!.textContent).not.toContain("Continue par « aucune »")
    expect(section.textContent).toContain("Une tâche en attente reste dans « En attente » jusqu’à ce qu’un workflow la retrouve par ces clés, ou que vous la terminiez vous-même.")
  })

  it("n’affiche aucune section sans attente ni recherche de tâche", () => {
    const plain = { ...definition, steps: [{ id: "done", output: { route: "'done'" } }] }
    expect(activatable(card(plain))).toBe(true)
    render(<CardView card={card(plain)} onAnswer={async () => {}} />)
    expect(document.querySelector('[data-section="card-waits"]')).toBeNull()
    expect(screen.queryByText("Attentes et recherches de tâches")).toBeNull()
  })
})
