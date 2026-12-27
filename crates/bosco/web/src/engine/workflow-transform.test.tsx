// @vitest-environment jsdom
import { createRef } from "react"
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { activatable, transformAsks, type RunQuestion, type RunDetail, type WorkflowDetail } from "./api"
import { readDefinitions, parseDefinition } from "./definition"
import { ProposedDefinition } from "./proposed-definition"
import { WorkflowCanvas } from "./workflow-canvas"
import { definitionSteps, layoutGraph, runTrace, type WorkflowGraph } from "./workflow-graph"
import { EngineWorkflows } from "./workflows"
import type { Offered } from "./definition"

const jsonReply = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } })
const settle = () => act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)) })

const transform = { id: "shape", transform: { program: "invoice = source['invoice']\n{'total_cents': invoice['amount_cents'], 'label': invoice['supplier']}", arguments: { source: "event.payload" }, result: { total_cents: { type: "integer" }, label: { type: "string" } } } }
const definition = { lang: 1, kind: "workflow", id: "invoice-shape", mode: "parallel", sensitivity: "private", inputs: [], subscribe: [], limits: { allowance_s: 60 }, outputs: {}, steps: [{ id: "check", if: "True", then: [transform], else: [{ id: "loop", loop: { over: "items", as: "item", max: 1, do: [transform] } }] }] }
const proposal = (body = definition): RunQuestion & Offered => ({ id: "proposal", state: "pending", subject: { kind: "change" }, request: {}, options: ["approve"], binding: "a".repeat(64), created_at: "", expires_at: "2099-01-01T00:00:00Z", change: { target_kind: "workflow", target_id: "invoice-shape", version: 1, proposed_hash: "b".repeat(64), rights_delta: { added: [], removed: [] }, affected_readers: [], sentence: "Transforme une facture", definition: JSON.stringify(body) } })

afterEach(() => { cleanup(); vi.unstubAllGlobals(); window.location.hash = "" })

describe("transformations N1", () => {
  it("lit les transformations imbriquées et leurs limites par défaut, et refuse les formes illisibles", () => {
    expect(transformAsks(parseDefinition(JSON.stringify(definition)))?.asks).toHaveLength(2)
    expect(transformAsks(parseDefinition(JSON.stringify(definition)))?.asks[0].limits).toEqual({ cpu_ms: 1000, memory_bytes: 67_108_864, output_bytes: 1_048_576 })
    for (const bad of [
      { ...transform, transform: { ...transform.transform, program: " " } },
      { ...transform, transform: { ...transform.transform, arguments: { source: "" } } },
      { ...transform, transform: { ...transform.transform, result: {} } },
      { ...transform, transform: { ...transform.transform, result: { x: { type: "object" } } } },
      { ...transform, transform: { ...transform.transform, limits: { cpu_ms: 0 } } },
      { ...transform, transform: { ...transform.transform, limits: { unknown: 1 } } },
    ]) expect(transformAsks(parseDefinition(JSON.stringify({ ...definition, steps: [bad] })))).toBeNull()
  })

  it("montre le programme, les données, la sortie, les limites et bloque l’activation si nécessaire", () => {
    expect(activatable(readDefinitions(proposal()))).toBe(true)
    render(<ProposedDefinition offered={proposal()} answer={async () => {}} />)
    const section = document.querySelector<HTMLElement>('[data-section="proposal-transform-steps"]')!
    expect(section.textContent).toContain(transform.transform.program)
    expect(section.textContent).toContain("source = event.payload")
    expect(section.textContent).toContain("shape.total_cents (integer)")
    for (const words of ["sans fichier", "réseau", "horloge", "variable d’environnement"]) expect(section.textContent).toContain(words)
    const malformed = proposal({ ...definition, steps: [{ ...transform, transform: { ...transform.transform, program: "" } }] } as unknown as typeof definition)
    expect(activatable(readDefinitions(malformed))).toBe(false)
    cleanup(); render(<ProposedDefinition offered={malformed} answer={async () => {}} />)
    expect(document.querySelector('[data-transform-check="unreadable"]')).toBeTruthy()
    expect(screen.queryByRole("button", { name: /^Activer/ })).toBeNull()
  })

  it("décrit les listes, les objets et les champs facultatifs dans la sortie attendue", () => {
    const shaped = { ...transform, transform: { ...transform.transform, result: {
      tags: { type: "array", items: { type: "string" } },
      offers: { type: "array", items: { type: "object", required: ["title", "url", "price"], properties: {
        title: { type: "string" }, url: { type: "string" }, price: { type: "number" }, note: { type: "string" },
      } } },
      meta: { type: "object", required: ["name", "tags"], properties: {
        name: { type: "string" }, tags: { type: "array", items: { type: "string" } }, description: { type: "string" },
      } },
    } } }
    const body = { ...definition, steps: [shaped] } as unknown as typeof definition
    expect(transformAsks(parseDefinition(JSON.stringify(body)))?.asks[0].result).toEqual([
      ["tags", "liste de string"],
      ["offers", "liste de : title (string), url (string), price (number), note (string, facultatif)"],
      ["meta", "objet : name (string), tags (liste de string), description (string, facultatif)"],
    ])
    render(<ProposedDefinition offered={proposal(body)} answer={async () => {}} />)
    const section = document.querySelector<HTMLElement>('[data-section="proposal-transform-steps"]')!
    expect(section.textContent).toContain("shape.tags (liste de string)")
    expect(section.textContent).toContain("shape.offers (liste de : title (string), url (string), price (number), note (string, facultatif))")
    expect(section.textContent).toContain("shape.meta (objet : name (string), tags (liste de string), description (string, facultatif))")
  })

  it.each([
    ["un mot-clé inconnu", { type: "array", items: { type: "string" }, minItems: 1 }],
    ["quatre conteneurs imbriqués", { type: "array", items: { type: "array", items: { type: "array", items: { type: "array", items: { type: "string" } } } } }],
    ["un champ requis non déclaré", { type: "object", properties: { title: { type: "string" } }, required: ["titel"] }],
  ])("rend la transformation illisible pour %s", (_, field) => {
    const bad = { ...transform, transform: { ...transform.transform, result: { offers: field } } }
    expect(transformAsks(parseDefinition(JSON.stringify({ ...definition, steps: [bad] })))).toBeNull()
    const malformed = proposal({ ...definition, steps: [bad] } as unknown as typeof definition)
    expect(activatable(readDefinitions(malformed))).toBe(false)
    render(<ProposedDefinition offered={malformed} answer={async () => {}} />)
    expect(document.querySelector('[data-transform-check="unreadable"]')).toBeTruthy()
  })
})

const graph: WorkflowGraph = { nodes: [{ id: "shape", kind: "transform", label: "Transforme la facture" }], edges: [] }
const workflow: WorkflowDetail = { id: "invoice-shape", state: "enabled", mode: "parallel", active_version: 1, subscriptions: [], failure_streak: 0, outputs: [], graph }
const steps = definitionSteps({ steps: [transform] })
const run = (failure?: string): RunDetail => ({ id: "run", workflow_id: "invoice-shape", definition_version: 1, state: failure ? "failed" : "succeeded", path: [{ node_id: "shape", iteration: 0, failure }], truncated: false, outputs: [], effects: [] })

it("dessine l’état réussi et l’échec transform", () => {
  const draw = (detail: RunDetail) => render(<WorkflowCanvas id="invoice-shape" graph={graph} steps={steps} selected={null} onSelect={() => {}} zoom={1} trace={runTrace(graph, workflow, detail)} run={detail} layout={layoutGraph(graph, steps)} positions={new Map()} move={() => {}} viewport={createRef()} movable />)
  draw(run())
  expect(document.querySelector('[data-node-id="shape"]')?.textContent).toContain("Transformation enregistrée")
  cleanup(); draw(run("transform_time_limit"))
  const node = document.querySelector<HTMLElement>('[data-node-id="shape"]')!
  expect(node.dataset.trace).toBe("stopped")
  expect(node.textContent).toContain("Limite de temps de calcul dépassée")
})

it("décrit une liste de textes dans l’inspecteur de la transformation", async () => {
  window.location.hash = "#workflows/invoice-shape"
  const shaped = { ...transform, transform: { ...transform.transform, result: {
    offers: { type: "array", items: { type: "string" } },
  } } }
  const detail: WorkflowDetail = {
    ...workflow, persona: "budget", graph: {
      nodes: [{ id: "shape", kind: "transform", label: "Transforme la facture" }], edges: [],
    },
  }
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const path = String(input)
    if (path.startsWith("/api/v1/workflows?")) return jsonReply({ items: [detail], watermark: 0 })
    if (path === "/api/v1/workflows/invoice-shape") return jsonReply(detail)
    if (path === "/api/v1/workflows/invoice-shape/definition") return jsonReply({ definition: { ...definition, steps: [shaped] }, persona: "budget", version: 1 })
    if (path.startsWith("/api/v1/runs?")) return jsonReply({ items: [], watermark: 0 })
    if (path === "/api/v1/sources/webhook") return jsonReply({ status: "unprovisioned", configured: false, listener_eligible: false, accepting: false })
    return new Response(null, { status: 404 })
  }))
  render(<EngineWorkflows onSignedOut={() => {}} proposals={[]} />)
  await settle()
  await waitFor(() => expect(document.querySelector('[data-step-id="shape"]')).toBeTruthy())
  fireEvent.click(screen.getByRole("tab", { name: "Étapes" }))
  fireEvent.click(document.querySelector('[data-step-id="shape"]')!)
  await settle()
  const settings = document.querySelector<HTMLElement>('[data-section="transform-settings"]')!
  expect(settings.textContent).toContain("shape.offers (liste de string)")
})
