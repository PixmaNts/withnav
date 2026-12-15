// @vitest-environment jsdom
import { createRef } from "react"
import { cleanup, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import { activatable, transformAsks, type EngineCard, type RunDetail, type WorkflowDetail } from "./api"
import { CardView } from "./cards"
import { WorkflowCanvas } from "./workflow-canvas"
import { definitionSteps, layoutGraph, runTrace, type WorkflowGraph } from "./workflow-graph"

const transform = { id: "shape", transform: { program: "invoice = source['invoice']\n{'total_cents': invoice['amount_cents'], 'label': invoice['supplier']}", arguments: { source: "event.payload" }, result: { total_cents: { type: "integer" }, label: { type: "string" } } } }
const definition = { lang: 1, kind: "workflow", id: "invoice-shape", mode: "parallel", sensitivity: "private", inputs: [], subscribe: [], limits: { allowance_s: 60 }, outputs: {}, steps: [{ id: "check", if: "True", then: [transform], else: [{ id: "loop", loop: { over: "items", as: "item", max: 1, do: [transform] } }] }] }
const card = (body = definition): EngineCard => ({ id: "card", state: "pending", subject: { kind: "change" }, request: {}, options: ["approve"], urgent: false, binding: "a".repeat(64), created_at: "", expires_at: "2099-01-01T00:00:00Z", change: { target_kind: "workflow", target_id: "invoice-shape", version: 1, proposed_hash: "b".repeat(64), rights_delta: { added: [], removed: [] }, affected_readers: [], sentence: "Transforme une facture", definition: JSON.stringify(body) } })

afterEach(cleanup)

describe("transformations N1", () => {
  it("lit les transformations imbriquées et leurs limites par défaut, et refuse les formes illisibles", () => {
    expect(transformAsks(JSON.stringify(definition))?.asks).toHaveLength(2)
    expect(transformAsks(JSON.stringify(definition))?.asks[0].limits).toEqual({ cpu_ms: 1000, memory_bytes: 67_108_864, output_bytes: 1_048_576 })
    for (const bad of [
      { ...transform, transform: { ...transform.transform, program: " " } },
      { ...transform, transform: { ...transform.transform, arguments: { source: "" } } },
      { ...transform, transform: { ...transform.transform, result: {} } },
      { ...transform, transform: { ...transform.transform, result: { x: { type: "object" } } } },
      { ...transform, transform: { ...transform.transform, limits: { cpu_ms: 0 } } },
      { ...transform, transform: { ...transform.transform, limits: { unknown: 1 } } },
    ]) expect(transformAsks(JSON.stringify({ ...definition, steps: [bad] }))).toBeNull()
  })

  it("montre le programme, les données, la sortie, les limites et bloque l’activation si nécessaire", () => {
    expect(activatable(card())).toBe(true)
    render(<CardView card={card()} onAnswer={async () => {}} />)
    const section = document.querySelector<HTMLElement>('[data-section="card-transform-steps"]')!
    expect(section.textContent).toContain(transform.transform.program)
    expect(section.textContent).toContain("source = event.payload")
    expect(section.textContent).toContain("shape.total_cents (integer)")
    for (const words of ["sans fichier", "réseau", "horloge", "variable d’environnement"]) expect(section.textContent).toContain(words)
    const malformed = card({ ...definition, steps: [{ ...transform, transform: { ...transform.transform, program: "" } }] } as unknown as typeof definition)
    expect(activatable(malformed)).toBe(false)
    cleanup(); render(<CardView card={malformed} onAnswer={async () => {}} />)
    expect(document.querySelector('[data-transform-check="unreadable"]')).toBeTruthy()
    expect(screen.queryByRole("button", { name: /^Activer/ })).toBeNull()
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
