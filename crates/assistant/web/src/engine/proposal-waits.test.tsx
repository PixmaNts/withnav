// @vitest-environment jsdom
import { cleanup, render, screen, within } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import { activatable, taskWaits, type RunQuestion } from "./api"
import { readDefinitions, parseDefinition } from "./definition"
import { ProposedDefinition } from "./proposed-definition"
import type { Offered } from "./definition"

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
const proposal = (body: object = definition): RunQuestion & Offered => ({ id: "proposal", state: "pending", subject: { kind: "change" }, request: {}, options: ["approve"], binding: "a".repeat(64), created_at: "", expires_at: "2099-01-01T00:00:00Z", change: { target_kind: "workflow", target_id: "wait-routes", version: 1, proposed_hash: "b".repeat(64), rights_delta: { added: [], removed: [] }, affected_readers: [], sentence: "Ouvre une attente puis la retrouve", definition: JSON.stringify(body) } })

afterEach(cleanup)

describe("attentes et recherches de tâches sur la carte d’approbation", () => {
  it("lit la tâche créée en attente et les recherches imbriquées, et rend la carte activable", () => {
    const read = taskWaits(parseDefinition(JSON.stringify(definition)))!
    expect(read.creations.map(({ step, creation }) => [step, creation.waiting_for])).toEqual([
      ["open", { reference: "event.payload.reference", supplier: "event.payload.supplier" }],
    ])
    expect(read.finds.map(({ step, findTasks, find }) => [step, findTasks, find.category])).toEqual([
      ["match", true, "'attentes'"],
      ["lookup", false, "'attentes'"],
    ])
    expect(activatable(readDefinitions(proposal()))).toBe(true)
    expect(taskWaits(parseDefinition("not json"))).toBeNull()
    expect(taskWaits(parseDefinition("{}"))).toBeNull()
  })

  it("montre l’étape, les clés, les critères, les trois issues et la phrase sur les attentes", () => {
    render(<ProposedDefinition offered={proposal()} answer={async () => {}} />)
    const section = document.querySelector<HTMLElement>('[data-section="proposal-waits"]')!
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
    expect(activatable(readDefinitions(proposal(plain)))).toBe(true)
    render(<ProposedDefinition offered={proposal(plain)} answer={async () => {}} />)
    expect(document.querySelector('[data-section="proposal-waits"]')).toBeNull()
    expect(screen.queryByText("Attentes et recherches de tâches")).toBeNull()
  })

  const autoStep = (id: string, assignee: string) => ({
    id, task: { create: { assignee, start: "auto", title: "event.payload.text", category: "notes", data: {} } },
  })

  it("annonce le démarrage automatique demandé avec le persona du destinataire", () => {
    const body = { ...definition, steps: [autoStep("buy", "persona:shopper")] }
    render(<ProposedDefinition offered={proposal(body)} answer={async () => {}} />)
    const section = document.querySelector<HTMLElement>('[data-section="proposal-waits"]')!
    expect(section).toBeTruthy()
    expect(section.querySelector('[data-auto-start-step="buy"]')).toBeTruthy()
    expect(section.textContent).toContain("Démarrage automatique demandé : Shopper travaillera seul sur cette tâche si ses tâches automatiques sont activées. Le contenu lui arrive comme du texte cité.")
  })

  it("lit aussi une demande de démarrage automatique dans le corps d’une boucle", () => {
    const body = {
      ...definition,
      steps: [{ id: "each", loop: { over: "event.payload.items", max: 3, as: "item", do: [autoStep("created", "persona:shopper")] } }],
    }
    render(<ProposedDefinition offered={proposal(body)} answer={async () => {}} />)
    const section = document.querySelector<HTMLElement>('[data-section="proposal-waits"]')!
    expect(section).toBeTruthy()
    expect(section.querySelector('[data-auto-start-step="created"]')).toBeTruthy()
    expect(section.textContent).toContain("Démarrage automatique demandé : Shopper travaillera seul sur cette tâche si ses tâches automatiques sont activées. Le contenu lui arrive comme du texte cité.")
  })

  it("n’affiche aucune phrase de démarrage automatique sans l’option", () => {
    const body = {
      ...definition,
      steps: [{ id: "plain", task: { create: { assignee: "persona:shopper", title: "event.payload.text", category: "notes", data: {} } } }],
    }
    render(<ProposedDefinition offered={proposal(body)} answer={async () => {}} />)
    expect(document.body.textContent).not.toContain("Démarrage automatique demandé")
    expect(document.querySelector('[data-section="proposal-waits"]')).toBeNull()
  })

  it("annonce l’envoi du résultat sur Telegram pour une création qui le demande", () => {
    const step = {
      id: "notify",
      task: { create: { assignee: "owner", send_result: "telegram", title: "event.payload.text", category: "notes", data: {} } },
    }
    const body = { ...definition, steps: [step] }
    expect(taskWaits(parseDefinition(JSON.stringify(body)))!.resultRequests).toEqual([{ step: "notify" }])
    render(<ProposedDefinition offered={proposal(body)} answer={async () => {}} />)
    const section = document.querySelector<HTMLElement>('[data-section="proposal-waits"]')!
    expect(section).toBeTruthy()
    expect(section.querySelector('[data-result-request-step="notify"]')).toBeTruthy()
    expect(section.textContent).toContain("Le résultat de cette tâche vous sera envoyé sur Telegram quand elle sera terminée.")
  })

  it("annonce l’envoi du résultat demandé dans le corps d’une boucle", () => {
    const body = {
      ...definition,
      steps: [{
        id: "each",
        loop: {
          over: "event.payload.items", max: 3, as: "item",
          do: [{ id: "created", task: { create: { assignee: "owner", send_result: "telegram", title: "item", category: "notes", data: {} } } }],
        },
      }],
    }
    render(<ProposedDefinition offered={proposal(body)} answer={async () => {}} />)
    const section = document.querySelector<HTMLElement>('[data-section="proposal-waits"]')!
    expect(section).toBeTruthy()
    expect(section.querySelector('[data-result-request-step="created"]')).toBeTruthy()
    expect(section.textContent).toContain("Le résultat de cette tâche vous sera envoyé sur Telegram quand elle sera terminée.")
  })

  it("n’affiche aucune phrase d’envoi de résultat sans l’option", () => {
    const body = {
      ...definition,
      steps: [{ id: "plain", task: { create: { assignee: "owner", title: "event.payload.text", category: "notes", data: {} } } }],
    }
    render(<ProposedDefinition offered={proposal(body)} answer={async () => {}} />)
    expect(document.body.textContent).not.toContain("Le résultat de cette tâche vous sera envoyé sur Telegram")
    expect(document.querySelector('[data-section="proposal-waits"]')).toBeNull()
  })
})
