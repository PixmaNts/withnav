// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { listTasks } from "./api"
import { EngineWorkflows } from "./workflows"

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } })
const settle = () => act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)) })

const definition = {
  lang: 1, kind: "workflow", id: "wait-flow", persona: "budget", mode: "parallel", sensitivity: "private", inputs: [],
  subscribe: [{ event: "owner.note@1" }], limits: { allowance_s: 60 }, outputs: { route: { type: "string" } },
  steps: [
    { id: "wait", task: { create: { assignee: "owner", title: "event.payload.text", category: "attentes", data: {},
      waiting_for: { reference: "event.payload.reference", supplier: "event.payload.supplier" } } } },
    { id: "match", find_tasks: {
      category: "'attentes'", assignee: "'owner'", state: "'waiting'",
      waiting_for: { reference: "event.payload.reference" },
      none: [{ id: "none_out", output: { route: "'none'" } }],
      one: [{ id: "one_out", output: { route: "'one'" } }],
      several: [{ id: "several_out", output: { route: "'several'" } }],
    } },
    { id: "lookup", task: { find: { category: "'attentes'", waiting_for: { reference: "event.payload.reference" } } } },
    { id: "done", output: { route: "'done'" } },
  ],
}
const graph = {
  nodes: [
    { id: "event", kind: "trigger", label: "owner.note@1" },
    { id: "wait", kind: "task", label: "tâche" },
    { id: "match", kind: "find_tasks", label: "Chercher" },
    { id: "none_out", kind: "output", label: "route = 'none'" },
    { id: "one_out", kind: "output", label: "route = 'one'" },
    { id: "several_out", kind: "output", label: "route = 'several'" },
    { id: "lookup", kind: "task", label: "tâche" },
    { id: "done", kind: "output", label: "route = 'done'" },
  ],
  edges: [
    { from: "event", to: "wait" },
    { from: "wait", to: "match" },
    { from: "match", to: "none_out", label: "none" },
    { from: "match", to: "one_out", label: "one" },
    { from: "match", to: "several_out", label: "several" },
    { from: "none_out", to: "lookup" },
    { from: "one_out", to: "lookup" },
    { from: "several_out", to: "lookup" },
    { from: "lookup", to: "done" },
  ],
}
const detail = {
  id: "wait-flow", state: "enabled", mode: "parallel", persona: "budget", active_version: 1,
  subscriptions: [{ kind: "owner.note", version: 1 }], failure_streak: 0, outputs: [],
  definition_hash: "a".repeat(64), graph,
}

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  window.location.hash = ""
})

describe("workflow waits in the inspector", () => {
  it("explains find_tasks criteria and routes, and the waiting keys of task.create and task.find", async () => {
    window.location.hash = "#workflows/wait-flow"
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
      const path = String(input)
      if (path.startsWith("/api/v1/workflows?")) return json({ items: [detail], watermark: 0 })
      if (path === "/api/v1/workflows/wait-flow") return json(detail)
      if (path === "/api/v1/workflows/wait-flow/definition") return json({ definition, persona: "budget", version: 1 })
      if (path.startsWith("/api/v1/runs?")) return json({ items: [], watermark: 0 })
      if (path === "/api/v1/sources/webhook") return json({ status: "unprovisioned", configured: false, listener_eligible: false, accepting: false })
      return new Response(null, { status: 404 })
    }))
    render(<EngineWorkflows onSignedOut={() => {}} proposals={[]} />)
    await settle()
    await waitFor(() => expect(document.querySelector('[data-step-id="wait"]')).toBeTruthy())
    fireEvent.click(screen.getByRole("tab", { name: "Étapes" }))
    const inspector = document.querySelector<HTMLElement>('[data-section="workflow-inspector"]')!

    fireEvent.click(document.querySelector('[data-step-id="match"]')!)
    await settle()
    for (const word of ["Catégorie", "'attentes'", "Destinataire", "'owner'", "État", "'waiting'", "reference", "event.payload.reference"]) {
      expect(inspector.textContent).toContain(word)
    }
    for (const word of ["aucune", "une seule", "plusieurs", "ne choisit jamais"]) {
      expect(inspector.textContent).toContain(word)
    }
    for (const label of ["none", "one", "several"]) {
      expect(inspector.querySelector(`[data-port-label="${label}"]`)).toBeTruthy()
    }

    fireEvent.click(document.querySelector('[data-step-id="wait"]')!)
    await settle()
    for (const word of ["en attente", "reference", "event.payload.reference", "supplier", "event.payload.supplier"]) {
      expect(inspector.textContent).toContain(word)
    }

    fireEvent.click(document.querySelector('[data-step-id="lookup"]')!)
    await settle()
    for (const word of ["Catégorie", "'attentes'", "reference", "event.payload.reference"]) {
      expect(inspector.textContent).toContain(word)
    }
  })

  it("shows a task.create step's requested automatic start", async () => {
    const autoDefinition = {
      ...definition,
      id: "auto-flow",
      steps: [{ id: "auto", task: { create: { assignee: "persona:shopper", start: "auto", title: "event.payload.text", category: "notes", data: {} } } }],
    }
    const autoDetail = {
      ...detail,
      id: "auto-flow",
      graph: {
        nodes: [{ id: "event", kind: "trigger", label: "owner.note@1" }, { id: "auto", kind: "task", label: "tâche" }],
        edges: [{ from: "event", to: "auto" }],
      },
    }
    window.location.hash = "#workflows/auto-flow"
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
      const path = String(input)
      if (path.startsWith("/api/v1/workflows?")) return json({ items: [autoDetail], watermark: 0 })
      if (path === "/api/v1/workflows/auto-flow") return json(autoDetail)
      if (path === "/api/v1/workflows/auto-flow/definition") return json({ definition: autoDefinition, persona: "budget", version: 1 })
      if (path.startsWith("/api/v1/runs?")) return json({ items: [], watermark: 0 })
      if (path === "/api/v1/sources/webhook") return json({ status: "unprovisioned", configured: false, listener_eligible: false, accepting: false })
      return new Response(null, { status: 404 })
    }))
    render(<EngineWorkflows onSignedOut={() => {}} proposals={[]} />)
    await settle()
    await waitFor(() => expect(document.querySelector('[data-step-id="auto"]')).toBeTruthy())
    fireEvent.click(screen.getByRole("tab", { name: "Étapes" }))
    const inspector = document.querySelector<HTMLElement>('[data-section="workflow-inspector"]')!
    fireEvent.click(document.querySelector('[data-step-id="auto"]')!)
    await settle()
    expect(inspector.textContent).toContain("démarrage automatique demandé")
  })

  it("shows a task.create step's Telegram result request", async () => {
    const resultDefinition = {
      ...definition,
      id: "result-flow",
      steps: [{ id: "notify", task: { create: { assignee: "owner", send_result: "telegram", title: "event.payload.text", category: "notes", data: {} } } }],
    }
    const resultDetail = {
      ...detail,
      id: "result-flow",
      graph: {
        nodes: [{ id: "event", kind: "trigger", label: "owner.note@1" }, { id: "notify", kind: "task", label: "tâche" }],
        edges: [{ from: "event", to: "notify" }],
      },
    }
    window.location.hash = "#workflows/result-flow"
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
      const path = String(input)
      if (path.startsWith("/api/v1/workflows?")) return json({ items: [resultDetail], watermark: 0 })
      if (path === "/api/v1/workflows/result-flow") return json(resultDetail)
      if (path === "/api/v1/workflows/result-flow/definition") return json({ definition: resultDefinition, persona: "budget", version: 1 })
      if (path.startsWith("/api/v1/runs?")) return json({ items: [], watermark: 0 })
      if (path === "/api/v1/sources/webhook") return json({ status: "unprovisioned", configured: false, listener_eligible: false, accepting: false })
      return new Response(null, { status: 404 })
    }))
    render(<EngineWorkflows onSignedOut={() => {}} proposals={[]} />)
    await settle()
    await waitFor(() => expect(document.querySelector('[data-step-id="notify"]')).toBeTruthy())
    fireEvent.click(screen.getByRole("tab", { name: "Étapes" }))
    const inspector = document.querySelector<HTMLElement>('[data-section="workflow-inspector"]')!
    fireEvent.click(document.querySelector('[data-step-id="notify"]')!)
    await settle()
    expect(inspector.textContent).toContain("résultat envoyé sur Telegram")
  })
})

describe("task waiting pairs parsing", () => {
  it("reads waiting_pairs only when every value is text", async () => {
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
      const path = String(input)
      if (path === "/api/v1/tasks?limit=200") {
        return json({ items: [
          { id: "good", title: "Bon", state: "waiting", waiting_pairs: { reference: "F-2026-118", supplier: "EDF" } },
          { id: "bad", title: "Mauvais", state: "waiting", waiting_pairs: { reference: 3 } },
          { id: "list", title: "Liste", state: "waiting", waiting_pairs: ["a"] },
        ], watermark: 0 })
      }
      return new Response(null, { status: 404 })
    }))
    const tasks = await listTasks()
    expect(tasks.find((task) => task.id === "good")?.waiting_pairs).toEqual({ reference: "F-2026-118", supplier: "EDF" })
    expect(tasks.find((task) => task.id === "bad")?.waiting_pairs).toBeUndefined()
    expect(tasks.find((task) => task.id === "list")?.waiting_pairs).toBeUndefined()
  })
})
