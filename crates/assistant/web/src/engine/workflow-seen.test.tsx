// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { activatable, seenSteps, type RunQuestion, type WorkflowDetail } from "./api"
import { readDefinitions, parseDefinition } from "./definition"
import { ProposedDefinition } from "./proposed-definition"
import { EngineWorkflows } from "./workflows"
import type { Offered } from "./definition"

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } })
const settle = () => act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)) })

const seenStep = (id: string, set: string, key: string, mode: "check" | "add") => ({ id, seen: { set, key, mode } })
const definition = (steps: unknown[], id = "veille") => ({
  lang: 1, kind: "workflow", id, persona: "budget", mode: "parallel", sensitivity: "private", inputs: [],
  subscribe: [{ event: "owner.note@1" }], limits: { allowance_s: 60 }, outputs: {}, steps,
})
const proposal = (body: object): RunQuestion & Offered => ({
  id: "proposal-seen", state: "pending", subject: { kind: "change" },
  request: { target: { kind: "workflow", id: "veille" }, base_hash: null, proposed_hash: "a".repeat(64), rights_delta: { added: [], removed: [] } },
  options: ["approve"], binding: "b".repeat(64), created_at: "2026-12-12T19:00:00Z", expires_at: "2099-12-12T20:00:00Z",
  change: { target_kind: "workflow", target_id: "veille", version: 1, proposed_hash: "a".repeat(64), rights_delta: { added: [], removed: [] },
    affected_readers: [], sentence: "Retient les offres déjà vues.", definition: JSON.stringify(body) },
})

afterEach(() => { cleanup(); vi.unstubAllGlobals(); window.location.hash = "" })

describe("mémoire entre exécutions sur la carte d’approbation", () => {
  it("lit les étapes seen à toute profondeur et refuse les formes illisibles", () => {
    const nested = definition([{
      id: "each", loop: { over: "event.payload.items", max: 3, as: "item", do: [
        seenStep("known", "offers", "item.url", "check"),
        seenStep("remember", "offers", "item.url", "add"),
      ] },
    }])
    expect(seenSteps(parseDefinition(JSON.stringify(nested)))?.steps).toEqual([
      { step: "known", set: "offers", key: "item.url", mode: "check" },
      { step: "remember", set: "offers", key: "item.url", mode: "add" },
    ])
    expect(activatable(readDefinitions(proposal(nested)))).toBe(true)
    for (const bad of [
      { ...seenStep("x", "offers", "'u'", "check"), seen: { set: "Offers", key: "'u'", mode: "check" } },
      { ...seenStep("x", "offers", "'u'", "check"), seen: { set: "offers", key: "'u'", mode: "delete" } },
      { ...seenStep("x", "offers", "'u'", "check"), seen: { set: "offers", key: "'u'", mode: "check", extra: 1 } },
    ]) {
      expect(seenSteps(parseDefinition(JSON.stringify(definition([bad]))))).toBeNull()
      expect(activatable(readDefinitions(proposal(definition([bad]))))).toBe(false)
    }
    expect(seenSteps(parseDefinition("not json"))).toBeNull()
    expect(seenSteps(parseDefinition(JSON.stringify(definition([{ id: "out", output: { x: "True" } }]))))).toEqual({ steps: [] })
  })

  it("montre les ensembles lus, ajoutés ou les deux, y compris dans une boucle", () => {
    render(<ProposedDefinition offered={proposal(definition([seenStep("known", "offers", "'u'", "check")]))} answer={async () => {}} />)
    let section = document.querySelector<HTMLElement>('[data-section="proposal-seen"]')!
    expect(section.getAttribute("aria-label")).toBe("Mémoire entre exécutions")
    expect(section.textContent).toContain("Mémoire entre exécutions")
    expect(section.textContent).toContain("Lit des clés dans « offers »")
    cleanup()

    render(<ProposedDefinition offered={proposal(definition([seenStep("remember", "offers", "'u'", "add")]))} answer={async () => {}} />)
    section = document.querySelector<HTMLElement>('[data-section="proposal-seen"]')!
    expect(section.textContent).toContain("Ajoute des clés dans « offers »")
    cleanup()

    render(<ProposedDefinition offered={proposal(definition([
      seenStep("known", "offers", "'u'", "check"),
      seenStep("remember", "offers", "'u'", "add"),
    ]))} answer={() => {}} />)
    section = document.querySelector<HTMLElement>('[data-section="proposal-seen"]')!
    expect(section.textContent).toContain("Lit et ajoute des clés dans « offers »")
    cleanup()

    render(<ProposedDefinition offered={proposal(definition([{
      id: "each", loop: { over: "event.payload.items", max: 2, as: "item", do: [
        seenStep("known", "offers", "item", "check"),
        seenStep("remember", "offers", "item", "add"),
      ] },
    }]))} answer={() => {}} />)
    section = document.querySelector<HTMLElement>('[data-section="proposal-seen"]')!
    expect(section.textContent).toContain("Lit et ajoute des clés dans « offers »")
  })

  it("n’affiche rien pour une définition sans étape seen", () => {
    render(<ProposedDefinition offered={proposal(definition([{ id: "out", output: { x: "True" } }]))} answer={async () => {}} />)
    expect(document.querySelector('[data-section="proposal-seen"]')).toBeNull()
    expect(screen.queryByText("Mémoire entre exécutions")).toBeNull()
  })
})

const workflowDefinition = definition([
  seenStep("known", "offers", "item.url", "check"),
  seenStep("remember", "offers", "item.url", "add"),
])
const longKey = `https://exemple.test/${"x".repeat(100)}`
const workflowDetail = (seen: WorkflowDetail["seen"] = [{ set: "offers", count: 12, last_key: longKey }]): WorkflowDetail => ({
  id: "veille", state: "enabled", mode: "parallel", persona: "budget", active_version: 1,
  subscriptions: [{ kind: "owner.note", version: 1 }], failure_streak: 0, outputs: [], seen,
  graph: {
    nodes: [
      { id: "known", kind: "seen", label: "mémoire « offers » (check)" },
      { id: "remember", kind: "seen", label: "mémoire « offers » (add)" },
    ],
    edges: [],
  },
})

function serve(detail: WorkflowDetail) {
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const path = String(input)
    if (path.startsWith("/api/v1/workflows?")) return json({ items: [detail], watermark: 0 })
    if (path === "/api/v1/workflows/veille") return json(detail)
    if (path === "/api/v1/workflows/veille/definition") return json({ definition: workflowDefinition, persona: "budget", version: 1 })
    if (path.startsWith("/api/v1/runs?")) return json({ items: [], watermark: 0 })
    if (path === "/api/v1/sources/webhook") return json({ status: "unprovisioned", configured: false, listener_eligible: false, accepting: false })
    return new Response(null, { status: 404 })
  }))
}

describe("mémoire sur la page du workflow", () => {
  it("montre le compte et la dernière clé clippée à 80 caractères", async () => {
    window.location.hash = "#workflows/veille"
    serve(workflowDetail())
    render(<EngineWorkflows onSignedOut={() => {}} proposals={[]} />)
    await settle()
    await waitFor(() => expect(document.querySelector('[data-seen-summary="offers"]')).toBeTruthy())
    const line = document.querySelector<HTMLElement>('[data-seen-summary="offers"]')!
    expect(line.textContent).toContain("offers : 12 clés, dernière : https://exemple.test/")
    expect(line.textContent).toContain(longKey.slice(0, 80))
    expect(line.textContent).not.toContain(longKey.slice(0, 81))
  })

  it("n’affiche aucune mémoire quand le workflow n’a aucune clé", async () => {
    window.location.hash = "#workflows/veille"
    serve(workflowDetail([]))
    render(<EngineWorkflows onSignedOut={() => {}} proposals={[]} />)
    await settle()
    await waitFor(() => expect(document.querySelector('[data-step-id="known"]')).toBeTruthy())
    expect(document.querySelector("[data-seen-summary]")).toBeNull()
    expect(document.body.textContent).not.toContain("Mémoire entre exécutions")
  })

  it("montre l’ensemble, le mode et l’expression de la clé d’une étape seen dans l’inspecteur", async () => {
    window.location.hash = "#workflows/veille"
    serve(workflowDetail())
    render(<EngineWorkflows onSignedOut={() => {}} proposals={[]} />)
    await settle()
    await waitFor(() => expect(document.querySelector('[data-step-id="known"]')).toBeTruthy())
    fireEvent.click(screen.getByRole("tab", { name: "Étapes" }))
    fireEvent.click(document.querySelector('[data-step-id="known"]')!)
    await settle()
    let settings = document.querySelector<HTMLElement>('[data-section="seen-settings"]')!
    expect(settings).toBeTruthy()
    expect(settings.textContent).toContain("offers")
    expect(settings.textContent).toContain("vérifie si la clé est connue")
    expect(settings.textContent).toContain("item.url")
    fireEvent.click(document.querySelector('[data-step-id="remember"]')!)
    await settle()
    settings = document.querySelector<HTMLElement>('[data-section="seen-settings"]')!
    expect(settings.textContent).toContain("ajoute la clé")
    expect(settings.textContent).toContain("item.url")
  })
})
