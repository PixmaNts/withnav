// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { Admin } from "../admin"

// Replacing a model everywhere it is used: the dialog starts empty, the preview says what changes and what does not,
// the toast and a banner carry the undo for ten minutes. The shared safety behaviours stay in admin.test.tsx.

type Call = { method: string; path: string; body: unknown; headers: Record<string, string> }
type Reply = { status: number; body?: unknown; problem?: boolean }
type Route = (call: Call) => Reply | undefined
let calls: Call[] = []
const signedOut = vi.fn()

function serve(route: Route) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const call: Call = {
      method: init?.method ?? "GET",
      path: url.pathname + url.search,
      body: init?.body ? JSON.parse(String(init.body)) : null,
      headers: Object.fromEntries(new Headers(init?.headers).entries()),
    }
    calls.push(call)
    const reply = route(call) ?? { status: 404, body: { code: "not_found" }, problem: true }
    return {
      ok: reply.status >= 200 && reply.status < 300,
      status: reply.status,
      headers: new Headers(reply.problem ? { "content-type": "application/problem+json" } : { "content-type": "application/json" }),
      json: async () => reply.body ?? null,
    } as Response
  }))
}

const FLASH = "omniroute/combo/deepseek-v4-flash"
const SONNET = "omniroute/combo/claude-sonnet-5-5"
const TERRA = "omniroute/cx/gpt-5.6-terra-high"
const FIM = "omniroute/combo/codestral"
const OFF = "omniroute/combo/retired"
const ABROAD = "mistral/mistral-large"

const SOURCES = { context_window: "provider", max_output_tokens: "provider", supports_tools: "provider", images: "provider", thinking: "provider" }
const model = (alias: string, extra: Record<string, unknown> = {}) => ({
  alias, provider: alias.split("/")[0], model: alias.split("/").slice(1).join("/"), api: "chat", context_window: 200000, supports_tools: true,
  variants: {}, enabled: true, provider_enabled: true, used_by: [], capability_sources: SOURCES, ...extra,
})

const STATE = {
  revision: 7,
  providers: [
    { id: "omniroute", label: "OmniRoute", base_url: "https://omniroute.example/v1", header_names: [], connect_timeout_ms: 5000, request_timeout_ms: 600000, proxy: true, enabled: true, credential: "stored", models: 5 },
    { id: "mistral", label: "Mistral", base_url: "https://api.mistral.ai/v1", header_names: [], connect_timeout_ms: 5000, request_timeout_ms: 600000, enabled: false, credential: "stored", models: 1 },
  ],
  models: [
    model(FLASH, { used_by: ["agents.assistant"] }),
    model(SONNET, { variants: { high: { effort: "high" }, low: { effort: "low" } } }),
    model(TERRA, { used_by: ["agents.coordinator", "workflow classer-factures"] }),
    model(FIM, { api: "fim" }),
    model(OFF, { enabled: false }),
    model(ABROAD, { provider_enabled: false }),
  ],
  agents: [{ role: "assistant", model: FLASH }, { role: "coordinator", model: TERRA }],
  layers: [],
  default_agent: "assistant",
  workflow_decision: null,
  workflow_decision_default: "systemone/built-in",
  import_problem: null,
  gone_models: [{ alias: TERRA, provider: "omniroute", model: "cx/gpt-5.6-terra-high", used_by: ["agents.coordinator", "workflow classer-factures"] }],
  last_change: { revision: 7, at: "2026-12-16T09:00:00Z", actor: "owner" },
  files_in_sync: true,
}

const PREVIEW = {
  alias: TERRA, roles: ["agents.coordinator"], personas: ["comptable"], workflows: ["classer-factures"], conversations: 3,
  not_changed: [{ workflow: "relance-unique-2026-11", reason: "one_shot_past" }],
}
const APPLIED = {
  revision: 8, changed: PREVIEW, card_ids: ["card-41"], not_changed: [{ workflow: "relance-unique-2026-11", reason: "one_shot_past" }, { workflow: "bilan", reason: "proposal_refused" }],
  undo_token: "tok-1",
}
const UNDONE = { revision: 9, withdrawn_card_ids: ["card-41"], failed_card_ids: [] }

const SOURCE_PATH = `/api/v1/admin/models/${encodeURIComponent(TERRA)}`
const AFTER = { ...STATE, revision: 8, agents: [{ role: "assistant", model: FLASH }, { role: "coordinator", model: SONNET }], gone_models: [] }

type Overrides = { preview?: Reply; replace?: Reply; undo?: Reply; state?: unknown }
const route = (over: Overrides = {}) => {
  let replaced = false
  return (call: Call): Reply | undefined => {
    if (call.path === "/api/v1/admin") return { status: 200, body: replaced ? AFTER : (over.state ?? STATE) }
    if (call.method === "POST" && call.path === `${SOURCE_PATH}/replace-preview`) return over.preview ?? { status: 200, body: PREVIEW }
    if (call.method === "POST" && call.path === `${SOURCE_PATH}/replace`) {
      const reply = over.replace ?? { status: 200, body: APPLIED }
      if (reply.status === 200) replaced = true
      return reply
    }
    if (call.method === "POST" && call.path === "/api/v1/admin/models/replace/tok-1/undo") return over.undo ?? { status: 200, body: UNDONE }
    return undefined
  }
}

beforeEach(() => { Element.prototype.getAnimations ??= () => [] })
afterEach(() => {
  // Each screen of the menu has its address: the next test starts on none.
  location.hash = ""
  cleanup()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
  signedOut.mockReset()
})

const nav = (label: string) => fireEvent.click(within(screen.getByRole("navigation", { name: "Administration" })).getByRole("button", { name: new RegExp(`^${label}`) }))
const toast = () => document.querySelector("[data-section=admin-toast]") as HTMLElement
const modelRow = (alias: string) => document.querySelector(`[data-model="${alias}"]`) as HTMLElement
const posts = (suffix: string) => calls.filter((call) => call.method === "POST" && call.path.endsWith(suffix))
// The dialog is a top-layer popover jsdom does not show: found by its role attribute, its controls with `hidden`.
const dialog = () => document.querySelector('[role="dialog"]') as HTMLElement
const inside = () => {
  const query = within(dialog())
  return {
    ...query,
    getByRole: (role: Parameters<typeof query.getByRole>[0], options?: Parameters<typeof query.getByRole>[1]) => query.getByRole(role, { hidden: true, ...options }),
    findByRole: (role: Parameters<typeof query.findByRole>[0], options?: Parameters<typeof query.findByRole>[1]) => query.findByRole(role, { hidden: true, ...options }),
    queryByRole: (role: Parameters<typeof query.queryByRole>[0], options?: Parameters<typeof query.queryByRole>[1]) => query.queryByRole(role, { hidden: true, ...options }),
  }
}
const picker = () => inside().getByLabelText("Remplacer par") as HTMLSelectElement

async function openModels(over: Overrides = {}) {
  serve(route(over))
  render(<Admin onSignedOut={signedOut} />)
  await screen.findByText("OmniRoute")
  nav("Modèles")
}
async function openDialog(over: Overrides = {}) {
  await openModels(over)
  fireEvent.click(within(document.querySelector("[data-section=gone-alert]") as HTMLElement).getByRole("button", { name: "Remplacer par…" }))
  await waitFor(() => expect(dialog()).toBeTruthy())
}
async function choose(alias: string) {
  fireEvent.change(picker(), { target: { value: alias } })
}
async function preview(over: Overrides = {}) {
  await openDialog(over)
  await choose(SONNET)
  await inside().findByText("Ce qui change")
}
async function applied(over: Overrides = {}) {
  await preview(over)
  fireEvent.click(inside().getByRole("button", { name: /^Remplacer dans/ }))
  await screen.findByText(/Remplacé :/)
}

describe("Remplacer par…", () => {
  it("is offered on the gone alert, on the gone row and in the detail of any model in use, and not on an unused one", async () => {
    await openModels()
    expect(within(document.querySelector("[data-section=gone-alert]") as HTMLElement).getByRole("button", { name: "Remplacer par…" })).toBeTruthy()
    expect(within(modelRow(TERRA)).getByRole("button", { name: "Remplacer par…" })).toBeTruthy()
    fireEvent.click(within(modelRow(FLASH)).getByRole("button", { name: /deepseek-v4-flash/ }))
    const detail = screen.getByRole("complementary", { name: "Détail de combo/deepseek-v4-flash" })
    expect(within(detail).getByRole("button", { name: "Remplacer par…" })).toBeTruthy()
    fireEvent.click(within(modelRow(SONNET)).getByRole("button", { name: /claude-sonnet-5-5/ }))
    expect(within(screen.getByRole("complementary", { name: "Détail de combo/claude-sonnet-5-5" })).queryByRole("button", { name: "Remplacer par…" })).toBeNull()
  })

  it("starts empty: nothing selected, only enabled models of the same API kind but the model itself, and no preview before a choice", async () => {
    await openDialog()
    const select = picker()
    expect(select.value).toBe("")
    expect(Array.from(select.options).map((option) => option.value)).toEqual(["", FLASH, SONNET])
    expect(inside().queryByText("Ce qui change")).toBeNull()
    expect((inside().getByRole("button", { name: /^Remplacer dans|^Remplacer$/ }) as HTMLButtonElement).disabled).toBe(true)
    expect(posts("/replace-preview")).toHaveLength(0)
    expect(inside().getByText(/Rien ne bouge avant de confirmer/)).toBeTruthy()
  })

  it("says so when no other model of that kind is available", async () => {
    const alone = { ...STATE, models: STATE.models.filter((entry) => entry.alias === TERRA) }
    await openDialog({ state: alone })
    expect(Array.from(picker().options).map((option) => option.value)).toEqual([""])
    expect(inside().getByText(/Aucun autre modèle activé de même type/)).toBeTruthy()
  })

  it("loads the preview of a choice: roles, personas, workflows with their approval card, and what stays as it is", async () => {
    await preview()
    const request = posts("/replace-preview")[0]
    expect(request.path).toBe(`${SOURCE_PATH}/replace-preview`)
    expect(request.body).toEqual({ to: SONNET, variant: null })
    expect(request.headers["x-assistant-request"]).toBe("1")
    const changes = inside().getByRole("list", { name: "Ce qui change" })
    expect(within(changes).getByText(/Coordinateur/)).toBeTruthy()
    expect(within(changes).getByText(/comptable/)).toBeTruthy()
    const workflow = within(changes).getByText(/classer-factures/).closest("li") as HTMLElement
    expect(workflow.textContent).toContain("une carte d’approbation sera créée")
    const kept = inside().getByRole("list", { name: "Ce qui ne change pas" })
    expect(kept.textContent).toContain("relance-unique-2026-11")
    expect(kept.textContent).toContain("exécution unique déjà passée")
    expect(kept.textContent).toContain("Les conversations déjà ouvertes (3) et les exécutions en cours gardent leur modèle")
    expect((inside().getByRole("button", { name: "Remplacer dans 3 usages" }) as HTMLButtonElement).disabled).toBe(false)
  })

  it("offers the variants of the chosen model, optional, and sends the one picked", async () => {
    await openDialog()
    expect(inside().queryByLabelText(/Variante/)).toBeNull()
    await choose(SONNET)
    await inside().findByText("Ce qui change")
    const variant = inside().getByLabelText(/Variante/) as HTMLSelectElement
    expect(variant.value).toBe("")
    expect(Array.from(variant.options).map((option) => option.value)).toEqual(["", "high", "low"])
    fireEvent.change(variant, { target: { value: "high" } })
    await waitFor(() => expect(posts("/replace-preview")).toHaveLength(2))
    expect(posts("/replace-preview")[1].body).toEqual({ to: SONNET, variant: "high" })
  })

  it("names why a preview is refused, in French, and keeps replacing disabled", async () => {
    await openDialog({ preview: { status: 422, problem: true, body: { code: "invalid", errors: [{ code: "wrong_api", path: "/to", message: "x" }] } } })
    await choose(SONNET)
    expect((await inside().findByRole("alert")).textContent).toContain("n’est pas du même type")
    expect((inside().getByRole("button", { name: /^Remplacer dans|^Remplacer$/ }) as HTMLButtonElement).disabled).toBe(true)
  })

  it("replaces with the revision read, closes, and keeps what the owner needs: toast with Annuler, cards, models left alone, fresh state", async () => {
    await applied()
    const request = posts("/replace")[0]
    expect(request.path).toBe(`${SOURCE_PATH}/replace`)
    expect(request.body).toEqual({ to: SONNET, variant: null, revision: 7 })
    expect(request.headers["x-assistant-request"]).toBe("1")
    expect(dialog()).toBeNull()
    expect(within(toast()).getByText(/Remplacé : .*claude-sonnet-5-5/)).toBeTruthy()
    expect(within(toast()).getByRole("button", { name: "Annuler" })).toBeTruthy()
    const receipt = document.querySelector("[data-section=replacement-result]") as HTMLElement
    expect(receipt.textContent).toContain("1 carte d’approbation à décider")
    expect(within(receipt).getByRole("link", { name: /Voir les cartes/ }).getAttribute("href")).toBe("#aujourdhui")
    expect(receipt.textContent).toContain("relance-unique-2026-11")
    expect(receipt.textContent).toContain("exécution unique déjà passée")
    expect(receipt.textContent).toContain("bilan")
    expect(receipt.textContent).toContain("proposition refusée")
    const reads = calls.filter((call) => call.method === "GET" && call.path === "/api/v1/admin")
    expect(reads.length).toBeGreaterThanOrEqual(2)
    expect(document.querySelector("[data-section=gone-alert]")).toBeNull()
  })

  it("keeps the undo for ten minutes", async () => {
    const delays: number[] = []
    const real = window.setTimeout.bind(window)
    vi.spyOn(window, "setTimeout").mockImplementation(((handler: TimerHandler, delay?: number, ...rest: unknown[]) => {
      delays.push(delay ?? 0)
      return real(handler, delay, ...rest)
    }) as typeof window.setTimeout)
    await applied()
    expect(delays).toContain(10 * 60 * 1000)
  })

  it("undoes from the toast: restores, refreshes, says so", async () => {
    await applied()
    fireEvent.click(within(toast()).getByRole("button", { name: "Annuler" }))
    await screen.findByText(/Remplacement annulé/)
    const request = posts("/undo")[0]
    expect(request.path).toBe("/api/v1/admin/models/replace/tok-1/undo")
    expect(request.headers["x-assistant-request"]).toBe("1")
    expect(document.querySelector("[data-section=replacement-result]")).toBeNull()
    expect(within(toast()).queryByRole("button", { name: "Annuler" })).toBeNull()
    expect(calls.filter((call) => call.method === "GET" && call.path === "/api/v1/admin").length).toBeGreaterThanOrEqual(3)
  })

  it("undoes from the banner too, and names the cards that could not be withdrawn", async () => {
    await applied({ undo: { status: 200, body: { ...UNDONE, withdrawn_card_ids: [], failed_card_ids: ["card-41"] } } })
    fireEvent.click(within(document.querySelector("[data-section=replacement-result]") as HTMLElement).getByRole("button", { name: "Annuler le remplacement" }))
    await screen.findByText(/Remplacement annulé/)
    const left = document.querySelector("[data-section=replacement-result]") as HTMLElement
    expect(left.textContent).toContain("1 carte n’a pas pu être retirée")
    expect(left.textContent).toContain("card-41")
    expect(within(left).getByRole("link", { name: /Voir les cartes/ }).getAttribute("href")).toBe("#aujourdhui")
  })

  it("explains a 409 replacement_changed: something moved since, nothing was restored", async () => {
    await applied({ undo: { status: 409, problem: true, body: { code: "replacement_changed", errors: [{ code: "assignment_changed", path: "/agents/coordinator/model", message: "the assignment changed after replacement" }] } } })
    fireEvent.click(within(toast()).getByRole("button", { name: "Annuler" }))
    const alert = await screen.findByText(/modifié depuis le remplacement/)
    expect(alert.textContent).toContain("Rien n’a été restauré")
    expect(posts("/undo")).toHaveLength(1)
  })

  it("explains an expired undo (404) and drops the receipt's undo", async () => {
    await applied({ undo: { status: 404, problem: true, body: { code: "not_found" } } })
    fireEvent.click(within(toast()).getByRole("button", { name: "Annuler" }))
    await screen.findByText(/L’annulation n’est plus possible/)
    const receipt = document.querySelector("[data-section=replacement-result]") as HTMLElement
    expect(receipt).toBeTruthy()
    expect(within(receipt).queryByRole("button", { name: "Annuler le remplacement" })).toBeNull()
  })

  it("explains a refused undo (422): the previous model left the catalogue, and the undo stays available", async () => {
    await applied({ undo: { status: 422, problem: true, body: { code: "invalid", errors: [{ code: "unknown_model", path: "/agents/coordinator/model", message: "x" }] } } })
    fireEvent.click(within(toast()).getByRole("button", { name: "Annuler" }))
    await screen.findByText(/ancien modèle n’est plus au catalogue/)
    expect(within(document.querySelector("[data-section=replacement-result]") as HTMLElement).getByRole("button", { name: "Annuler le remplacement" })).toBeTruthy()
  })

  it.each([
    ["wrong_api", 422, "n’est pas du même type"],
    ["same_model", 422, "Choisissez un autre modèle"],
    ["persona_refused", 422, "Un persona refuse ce modèle : comptable: invalid"],
    ["disabled_model", 422, "désactivé"],
  ])("maps %s to a French message in the dialog and writes nothing", async (code, status, text) => {
    await preview({ replace: { status, problem: true, body: { code: "invalid", errors: [{ code, path: "/personas", message: "comptable: invalid" }] } } })
    fireEvent.click(inside().getByRole("button", { name: /^Remplacer dans/ }))
    const alert = await inside().findByText(new RegExp(text))
    expect(alert.textContent).toContain("Rien n’a été remplacé")
    expect(dialog()).toBeTruthy()
  })

  it("on a moved revision (409 settings_changed) says nothing was replaced and reads the settings again", async () => {
    await preview({ replace: { status: 409, problem: true, body: { code: "settings_changed", errors: [{ code: "", path: "", message: "settings are at revision 9" }] } } })
    const before = calls.filter((call) => call.method === "GET" && call.path === "/api/v1/admin").length
    fireEvent.click(inside().getByRole("button", { name: /^Remplacer dans/ }))
    await inside().findByText(/Les réglages ont changé ailleurs/)
    await waitFor(() => expect(calls.filter((call) => call.method === "GET" && call.path === "/api/v1/admin").length).toBeGreaterThan(before))
    expect(inside().getByText(/Rien n’a été remplacé/)).toBeTruthy()
  })

  it("signs out on a 401", async () => {
    await preview({ replace: { status: 401, problem: true, body: { code: "unauthorized" } } })
    fireEvent.click(inside().getByRole("button", { name: /^Remplacer dans/ }))
    await waitFor(() => expect(signedOut).toHaveBeenCalled())
  })

  it("refuses to replace while the assignments hold unsaved edits, and writes nothing", async () => {
    await openModels()
    nav("Rôles")
    const roleSelect = document.querySelector("[data-screen-panel=roles] select[aria-label^='Modèle du rôle']") as HTMLSelectElement
    fireEvent.change(roleSelect, { target: { value: SONNET } })
    nav("Modèles")
    fireEvent.click(within(document.querySelector("[data-section=gone-alert]") as HTMLElement).getByRole("button", { name: "Remplacer par…" }))
    await waitFor(() => expect(dialog()).toBeTruthy())
    await choose(SONNET)
    await inside().findByText("Ce qui change")
    expect(inside().getByText(/Enregistrez ou annulez vos modifications des rôles/)).toBeTruthy()
    expect((inside().getByRole("button", { name: /^Remplacer dans/ }) as HTMLButtonElement).disabled).toBe(true)
    expect(posts("/replace")).toHaveLength(0)
  })
})
