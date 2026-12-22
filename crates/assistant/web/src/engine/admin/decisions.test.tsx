// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { Admin } from "../admin"

type Call = { method: string; path: string; body: any }
let calls: Call[] = []
type Reply = { status: number; body?: unknown }
const problem = (status: number, code: string): Reply => ({ status, body: { code } })

function serve(route: (call: Call) => Reply | undefined) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const call = { method: init?.method ?? "GET", path: url.pathname + url.search, body: init?.body ? JSON.parse(String(init.body)) : null }
    calls.push(call)
    const reply = route(call) ?? problem(404, "not_found")
    const ok = reply.status < 300
    return {
      ok, status: reply.status,
      headers: new Headers({ "content-type": ok ? "application/json" : "application/problem+json" }),
      json: async () => reply.body ?? null,
    } as Response
  }))
}

const CHAT = "gateway/chat"
const SPARE = "gateway/spare"
const JEV = "gateway/jev"
const DEFAULT = "omniroute/openrouter/typesafe/jev-1.14"

const model = (alias: string, api: string, used_by: string[] = []) => ({
  alias, provider: "gateway", model: alias.slice("gateway/".length), api, supports_tools: false, variants: {}, enabled: true, provider_enabled: true, used_by,
})

const STATE = {
  revision: 7,
  providers: [{ id: "gateway", label: "Passerelle", base_url: "https://g.example/v1", header_names: [], connect_timeout_ms: 5000, request_timeout_ms: 600000, enabled: true, credential: "stored", models: 2 }],
  models: [model(CHAT, "chat", ["agents.assistant"]), model(SPARE, "chat")],
  agents: [{ role: "assistant", model: CHAT }],
  layers: [] as { role: string; model: string }[],
  default_agent: "assistant",
  workflow_decision: null as string | null,
  workflow_decision_default: DEFAULT,
  files_in_sync: true,
}
const WITH_JEV = {
  ...STATE,
  models: [...STATE.models, model(JEV, "systemone", ["layers.instinct", "workflow tri", "workflow veille"])],
  layers: [{ role: "instinct", model: JEV }],
  workflow_decision: JEV,
}

async function open(state: unknown, route: (call: Call) => Reply | undefined = () => undefined) {
  serve((call) => route(call) ?? (call.path === "/api/v1/admin" ? { status: 200, body: state } : undefined))
  render(<Admin onSignedOut={() => {}} />)
  await screen.findByText("Passerelle")
  fireEvent.click(within(screen.getByRole("navigation", { name: "Administration" })).getByRole("button", { name: /^Rôles/ }))
}

const writes = () => calls.filter((call) => call.method === "POST")
const toast = () => document.querySelector("[data-section=admin-toast]")!.textContent ?? ""
const pick = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } })
const declare = () => fireEvent.click(screen.getByRole("button", { name: "Déclarer et utiliser" }))
const openDeclare = () => {
  const details = document.querySelector("[data-section=admin-declare-decision]") as HTMLDetailsElement
  details.open = true
}

beforeEach(() => { Element.prototype.getAnimations ??= () => [] })
afterEach(() => { location.hash = ""; cleanup(); vi.unstubAllGlobals() })

describe("declaring a decision model from Rôles", () => {
  const DECLARED = { ...STATE, revision: 8, models: [STATE.models[0], { ...STATE.models[1], api: "systemone" }] }
  const route = (second: Reply) => (call: Call) => {
    if (call.method !== "POST") return undefined
    if (call.path === "/api/v1/admin/catalogue") return { status: 200, body: DECLARED }
    return second
  }

  it("is open when nothing speaks SystemOne, offers only models no role uses, and writes the catalogue then the assignment", async () => {
    await open(STATE, route({ status: 200, body: { ...DECLARED, revision: 9, layers: [{ role: "instinct", model: SPARE }] } }))
    expect((document.querySelector("[data-section=admin-declare-decision]") as HTMLDetailsElement).open).toBe(true)
    const choice = screen.getByLabelText("Modèle à déclarer") as HTMLSelectElement
    expect([...choice.options].map((option) => option.value)).toEqual(["", SPARE])
    pick("Modèle à déclarer", SPARE)
    declare()
    await waitFor(() => expect(writes()).toHaveLength(2))
    const [catalogue, assignments] = writes()
    expect(catalogue.body.revision).toBe(7)
    expect(catalogue.body.catalogue.models.find((m: any) => m.model === "spare")).toMatchObject({ api: "systemone", enabled: true })
    expect(assignments.body.revision).toBe(8)
    expect(assignments.body.assignments.layers).toEqual({ instinct: { model: SPARE } })
    expect(assignments.body.assignments.agents).toEqual({ assistant: { model: CHAT } })
    await waitFor(() => expect(toast()).toContain(`Enregistré : ${SPARE} est déclaré et affecté`))
  })

  it("declares a typed remote identifier for the workflows", async () => {
    await open(STATE, route({ status: 200, body: { ...DECLARED, revision: 9 } }))
    pick("Modèle à déclarer", "")
    pick("Connexion du modèle", "gateway")
    pick("Identifiant distant du modèle", " vendor/judge ")
    pick("À utiliser pour", "workflow")
    declare()
    await waitFor(() => expect(writes()).toHaveLength(2))
    expect(writes()[0].body.catalogue.models.at(-1)).toMatchObject({ provider: "gateway", model: "vendor/judge", api: "systemone", enabled: true })
    expect(writes()[1].body.assignments.workflow_decision).toBe("gateway/vendor/judge")
  })

  it("never turns a model a role uses into a decision model, even when its identifier is typed", async () => {
    await open(STATE)
    pick("Connexion du modèle", "gateway")
    pick("Identifiant distant du modèle", "chat")
    declare()
    expect(await screen.findByText(/sert déjà/)).toBeTruthy()
    expect(writes()).toHaveLength(0)
  })

  it("says exactly what was saved when the assignment is refused after the catalogue was written", async () => {
    await open(STATE, route(problem(500, "disk_full")))
    pick("Modèle à déclarer", SPARE)
    declare()
    await waitFor(() => expect(toast()).toContain(`Enregistré : ${SPARE} est déclaré comme modèle de décision.`))
    expect(toast()).toContain("Non enregistré : son affectation à la couche Décision (le disque de Bosco est plein ; libérez de la place, puis réessayez)")
    expect(toast()).not.toContain("Rien n’a été écrit")
  })

  it("says nothing was written when the catalogue is refused, and does not assign", async () => {
    await open(STATE, (call) => (call.method === "POST" ? problem(500, "disk_full") : undefined))
    pick("Modèle à déclarer", SPARE)
    declare()
    await waitFor(() => expect(toast()).toContain("Rien n’a été écrit"))
    expect(writes()).toHaveLength(1)
  })

  it("writes nothing over unsaved edits, and says why on the page", async () => {
    await open(STATE)
    fireEvent.change(screen.getByLabelText("Rôle par défaut"), { target: { value: "coordinator" } })
    openDeclare()
    pick("Modèle à déclarer", SPARE)
    expect((screen.getByRole("button", { name: "Déclarer et utiliser" }) as HTMLButtonElement).disabled).toBe(true)
    expect(document.querySelector("[data-declare-blocked]")!.textContent).toContain("Rôles")
    expect(writes()).toHaveLength(0)
  })
})

describe("testing a saved decision model", () => {
  const path = `/api/v1/admin/models/${encodeURIComponent(JEV)}/decision-test`
  const button = () => screen.getByRole("button", { name: "Tester la couche Décision" }) as HTMLButtonElement
  const answer = (body: object) => (call: Call) => (call.path === path ? { status: 200, body: { alias: JEV, ...body } } : undefined)

  it("shows the time of a correct answer", async () => {
    await open(WITH_JEV, answer({ ok: true, elapsed_ms: 412 }))
    fireEvent.click(button())
    expect(await screen.findByText("Réponse correcte en 412 ms.")).toBeTruthy()
    expect(writes().map((call) => call.path)).toEqual([path])
  })

  it.each([
    ["unknown_alias", "n’est pas dans le catalogue enregistré"],
    ["not_decision_model", "n’est pas de type « Décision »"],
    ["disabled", "est désactivé"],
    ["no_key", "Aucune clé"],
    ["timeout", "Pas de réponse en 10 secondes"],
    ["invalid_answer", "n’a pas la forme d’une décision"],
    ["wrong_answer", "fausse"],
    ["provider_unavailable", "Le fournisseur n’a pas répondu correctement"],
  ])("explains %s in a sentence", async (reason, words) => {
    await open(WITH_JEV, answer({ ok: false, elapsed_ms: 0, reason }))
    fireEvent.click(button())
    await waitFor(() => expect(document.querySelector("[data-decision-test]")!.textContent).toContain(words))
  })

  it("says a test already runs", async () => {
    await open(WITH_JEV, (call) => (call.path === path ? problem(409, "test_running") : undefined))
    fireEvent.click(button())
    expect(await screen.findByText(/Un autre test est en cours/)).toBeTruthy()
  })

  it("asks to save an unsaved choice first", async () => {
    await open({ ...WITH_JEV, models: [...WITH_JEV.models, model("gateway/other", "systemone")] })
    pick("Modèle de la couche Décision", "gateway/other")
    expect(button().disabled).toBe(true)
    expect(screen.getByText("Enregistrez les rôles pour tester ce choix.")).toBeTruthy()
  })
})

describe("the built-in default and the workflows", () => {
  it("says an absent default is unavailable and what gets refused", async () => {
    await open(STATE)
    const field = screen.getByLabelText("Modèle de décision des workflows") as HTMLSelectElement
    expect(field.options[0].textContent).toBe(`Par défaut (${DEFAULT}, indisponible)`)
    expect(document.querySelector("[data-workflow-decision-default]")!.textContent)
      .toContain("dont une étape decide ne nomme aucun modèle seront refusées tant que vous n’en choisissez pas un")
    expect((screen.getByRole("button", { name: "Tester le modèle de décision des workflows" }) as HTMLButtonElement).disabled).toBe(true)
  })

  it("lists the approved workflows of each decision model and opens the replacement dialog", async () => {
    await open(WITH_JEV)
    const uses = document.querySelector("[data-section=admin-decision-uses]") as HTMLElement
    expect(within(uses).getByRole("link", { name: "tri" }).getAttribute("href")).toBe("#workflows/tri")
    expect(within(uses).getByRole("link", { name: "veille" })).toBeTruthy()
    fireEvent.click(within(uses).getByRole("button", { name: `Remplacer ${JEV} par…` }))
    expect(document.querySelector('[role="dialog"]')).toBeTruthy()
  })
})
