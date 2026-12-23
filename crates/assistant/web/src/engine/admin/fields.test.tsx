// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { Admin } from "../admin"
import type { AdminProvider, ProviderDraft } from "../admin-api"
import { redirectsCredential } from "./shared"

type Call = { method: string; path: string; body: any }
let calls: Call[] = []

const ALIAS = "local/alpha"
const STATE = {
  revision: 1,
  providers: [{ id: "local", base_url: "https://local.example/v1", header_names: ["X-Old", "X-Title"], connect_timeout_ms: 5000, request_timeout_ms: 600000, enabled: true, credential: "stored", models: 1 }],
  models: [{
    alias: ALIAS, provider: "local", model: "alpha", api: "chat", supports_tools: false, enabled: true, provider_enabled: true,
    variants: { high: { reasoning_effort: "high", provider_pin: { only: ["a"] } }, low: { reasoning_effort: "low" }, spare: { verbosity: "low" } },
    default_variant: "low", used_by: ["agents.assistant"],
  }],
  gone_models: [],
  agents: [{ role: "assistant", model: ALIAS, variant: "high" }],
  layers: [],
  default_agent: "assistant",
  files_in_sync: true,
}

function serve(state: unknown = STATE) {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const call = { method: init?.method ?? "GET", path: new URL(String(input), "http://127.0.0.1").pathname, body: init?.body ? JSON.parse(String(init.body)) : null }
    calls.push(call)
    // No presets: the picker then offers the blank form.
    if (call.path.endsWith("/presets")) return { ok: false, status: 500, headers: new Headers(), json: async () => null } as Response
    return { ok: true, status: 200, headers: new Headers({ "content-type": "application/json" }), json: async () => state } as Response
  }))
}

beforeEach(() => { Element.prototype.getAnimations ??= () => [] })
afterEach(() => { location.hash = ""; cleanup(); vi.unstubAllGlobals() })

const nav = (label: string) => fireEvent.click(within(screen.getByRole("navigation", { name: "Administration" })).getByRole("button", { name: new RegExp(`^${label}`) }))
const open = async (state: unknown = STATE) => {
  serve(state)
  render(<Admin onSignedOut={() => {}} />)
  await screen.findByRole("heading", { level: 1, name: "Fournisseurs" })
}
const openModel = async (state: unknown = STATE) => {
  await open(state)
  nav("Modèles")
  fireEvent.click(document.querySelector("[data-action=select-model]") as HTMLElement)
}
const openProvider = async (state: unknown = STATE) => {
  await open(state)
  fireEvent.click(screen.getByRole("button", { name: /Modifier/ }))
}
const type = (label: string | RegExp, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } })
const click = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }))
const save = async () => {
  click("Enregistrer les fournisseurs et les modèles")
  await waitFor(() => expect(calls.some((call) => call.method === "POST")).toBe(true))
  return calls.find((call) => call.method === "POST")!.body.catalogue
}
const saveBar = () => screen.queryByRole("button", { name: "Enregistrer les fournisseurs et les modèles" })

describe("variants", () => {
  it("creates a variant from the reasoning effort", async () => {
    await openModel()
    click("Ajouter une variante")
    type("Nom de la variante", "medium")
    type("Effort de raisonnement", "medium")
    click("Valider la variante")
    expect((await save()).models[0].variants.medium).toEqual({ reasoning_effort: "medium" })
  })

  it("edits and renames a variant without dropping the keys the form does not know", async () => {
    await openModel({ ...STATE, agents: [] })
    click("Modifier la variante high")
    expect(JSON.parse((screen.getByLabelText("Autres réglages (JSON)") as HTMLTextAreaElement).value)).toEqual({ provider_pin: { only: ["a"] } })
    type("Nom de la variante", "deep")
    type("Effort de raisonnement", "max")
    click("Valider la variante")
    const { variants } = (await save()).models[0]
    expect(variants.deep).toEqual({ reasoning_effort: "max", provider_pin: { only: ["a"] } })
    expect(variants.high).toBeUndefined()
    expect(Object.keys(variants)).toEqual(["deep", "low", "spare"])
  })

  it.each(["{ nope", "[1]", "3"])("says next to the field that %s is not a JSON object, and changes nothing", async (text) => {
    await openModel()
    click("Modifier la variante spare")
    type("Autres réglages (JSON)", text)
    click("Valider la variante")
    expect(screen.getByRole("alert").textContent).toMatch(/JSON/)
    expect(screen.getByLabelText("Autres réglages (JSON)").getAttribute("aria-invalid")).toBe("true")
    expect(saveBar()).toBeNull()
  })

  it("refuses a variant name already taken", async () => {
    await openModel()
    click("Ajouter une variante")
    type("Nom de la variante", "low")
    click("Valider la variante")
    expect(screen.getByRole("alert").textContent).toMatch(/existe déjà/)
    expect(saveBar()).toBeNull()
  })

  it("removes an unused variant", async () => {
    await openModel()
    click("Retirer la variante spare")
    expect(Object.keys((await save()).models[0].variants)).toEqual(["high", "low"])
  })

  it.each([["high", "rôle Assistant (défaut)"], ["low", "variante par défaut du modèle"]])(
    "neither removes nor renames %s while %s uses it, and says so", async (name, user) => {
      await openModel()
      click(`Retirer la variante ${name}`)
      expect(screen.getByRole("alert").textContent).toContain(user)
      click(`Modifier la variante ${name}`)
      type("Nom de la variante", "autre")
      click("Valider la variante")
      expect(screen.getByRole("alert").textContent).toContain(user)
      expect(saveBar()).toBeNull()
    })
})

describe("extra headers", () => {
  const provider = async () => (await save()).providers.local

  it("keeps the headers that were not touched by name and sends only the new value", async () => {
    await openProvider()
    click("Remplacer la valeur de X-Title")
    type("Nouvelle valeur de X-Title", "secret-new")
    click("Valider l’en-tête")
    expect(document.body.textContent).not.toContain("secret-new")
    expect(await provider()).toMatchObject({ headers: { "X-Title": "secret-new" }, keep_headers: ["X-Old"] })
  })

  it("adds a header and keeps the stored ones", async () => {
    await openProvider()
    type("Nom du nouvel en-tête", "X-New")
    type("Valeur du nouvel en-tête", "v")
    click("Ajouter l’en-tête")
    expect(await provider()).toMatchObject({ headers: { "X-New": "v" }, keep_headers: ["X-Old", "X-Title"] })
  })

  it("replaces, never duplicates, a stored header added again in another case", async () => {
    await openProvider()
    type("Nom du nouvel en-tête", "x-title")
    type("Valeur du nouvel en-tête", "v")
    click("Ajouter l’en-tête")
    expect(await provider()).toMatchObject({ headers: { "x-title": "v" }, keep_headers: ["X-Old"] })
  })

  it("removes one header, and all of them explicitly", async () => {
    await openProvider()
    click("Retirer l’en-tête X-Old")
    click("Retirer l’en-tête X-Title")
    const sent = await provider()
    expect([sent.headers, sent.keep_headers]).toEqual([{}, []])
  })

  it("keeps a removal reversible", async () => {
    await openProvider()
    click("Retirer l’en-tête X-Old")
    click("Conserver X-Old")
    expect(saveBar()).toBeNull()
  })

  it("asks to keep every stored header by name on a save that did not touch them, so a rename cannot drop them", async () => {
    await openProvider()
    type("Identifiant", "renamed")
    expect(screen.getByText(/ne peuvent pas suivre/)).toBeTruthy()
    const { providers } = await save()
    expect(providers.renamed.keep_headers).toEqual(["X-Old", "X-Title"])
    expect(providers.renamed.headers).toBeUndefined()
  })

  it("refuses a header name the service would refuse, next to the field", async () => {
    await openProvider()
    type("Nom du nouvel en-tête", "bad name")
    type("Valeur du nouvel en-tête", "v")
    click("Ajouter l’en-tête")
    expect(screen.getByRole("alert").textContent).toMatch(/lettres/)
    expect(saveBar()).toBeNull()
  })
})

describe("headers and a connection that is added again, moved or renamed", () => {
  it("never restores the headers of a removed connection added again under the same identifier", async () => {
    await openProvider({ ...STATE, agents: [], models: [{ ...STATE.models[0], used_by: [] }] })
    click(/Retirer ce fournisseur/)
    click(/Confirmer le retrait/)
    fireEvent.click(screen.getAllByRole("button", { name: /Ajouter un fournisseur/ })[0])
    fireEvent.click(await screen.findByRole("button", { name: "Formulaire vide" }))
    type("Identifiant", "local")
    type("URL de base", "https://local.example/v1")
    const sent = (await save()).providers.local
    expect([sent.headers, sent.keep_headers]).toEqual([{}, undefined])
  })

  it.each(["X-Title", "x-title"])("asks for consent when the address moves and %s is typed again", async (header) => {
    await openProvider({ ...STATE, providers: [{ ...STATE.providers[0], header_names: ["X-Title"], credential: "missing" }] })
    type("URL de base", "https://elsewhere.example/v1")
    type("Nom du nouvel en-tête", header)
    type("Valeur du nouvel en-tête", "same")
    click("Ajouter l’en-tête")
    expect(document.querySelector("[data-confirm-redirect]")).toBeTruthy()
  })
})

describe("variants of an OmniRoute catalogue", () => {
  const state = {
    ...STATE,
    providers: [{ ...STATE.providers[0], catalog_format: "omniroute", proxy: true }],
    models: [{ ...STATE.models[0], variants: {}, default_variant: undefined }],
    agents: [{ role: "assistant", model: ALIAS }],
  }

  it("warns before the first one that it replaces every effort variant of the catalogue", async () => {
    await openModel(state)
    const section = document.querySelector("[data-section=model-variants]") as HTMLElement
    expect(section.textContent).toContain("toutes les variantes d’effort du catalogue disparaissent")
    expect(document.body.textContent).not.toContain("Aucune variante : ajoutez-en une ci-dessous.")
  })

  it("does not say on Rôles that such a model has no variant", async () => {
    await open(state)
    nav("Rôles")
    const row = document.querySelector('[data-agent="assistant"]') as HTMLElement
    expect(row.textContent).toContain("Le catalogue OmniRoute fournit les variantes de ce modèle.")
    expect(row.textContent).not.toContain("aucune variante")
  })
})

describe("provider proxy and model settings", () => {
  it("sets the proxy flag", async () => {
    await openProvider()
    fireEvent.click(screen.getByRole("checkbox", { name: /proxy/i }))
    expect((await save()).providers.local.proxy).toBe(true)
  })

  it("says why the proxy flag cannot be changed for an OmniRoute catalogue", async () => {
    await openProvider({ ...STATE, providers: [{ ...STATE.providers[0], catalog_format: "omniroute", proxy: true }] })
    const box = screen.getByRole("checkbox", { name: /proxy/i }) as HTMLInputElement
    expect([box.checked, box.disabled]).toEqual([true, true])
    expect(screen.getByText(/OmniRoute est toujours un proxy/)).toBeTruthy()
  })

  it("edits the label and the rare settings", async () => {
    await openModel()
    type("Nom affiché", "Alpha rapide")
    type("Raisonnement (ancien réglage)", "high")
    type("Historique du raisonnement", "omit")
    type("Appels d’outils en parallèle", "false")
    type("Entrée max (jetons)", "9000")
    type("Message max (jetons)", "4000")
    expect((await save()).models[0]).toMatchObject({
      label: "Alpha rapide", thinking: "high", reasoning_history: "omit", supports_parallel_tool_calls: false,
      max_input_tokens: 9000, max_message_tokens: 4000, capability_sources: { thinking: "owner" },
    })
  })

  it("keeps the rare settings under « Avancé », and clearing one leaves no edit", async () => {
    await openModel()
    const advanced = document.querySelector("[data-section=model-advanced]") as HTMLDetailsElement
    expect(advanced.open).toBe(false)
    expect(advanced.querySelectorAll("input, select")).toHaveLength(5)
    type("Entrée max (jetons)", "9")
    type("Entrée max (jetons)", "")
    type("Nom affiché", "x")
    type("Nom affiché", "")
    expect(saveBar()).toBeNull()
  })
})

describe("controls that cannot be used on Rôles", () => {
  const state = { ...STATE, models: [{ ...STATE.models[0], variants: {}, default_variant: undefined }], agents: [{ role: "assistant", model: ALIAS }] }

  it("says on the page why a layer cannot be added, and leads to the models", async () => {
    await open(state)
    nav("Rôles")
    const row = document.querySelector('[data-layer-absent="reflex"]') as HTMLElement
    expect(row.textContent).toContain("Aucun modèle activé dont l’API est « Complétion FIM ».")
    fireEvent.click(within(row).getByRole("button", { name: "Choisir le type d’un modèle" }))
    expect(screen.getByRole("heading", { level: 1, name: "Modèles" })).toBeTruthy()
  })

  it("says on the page why the variant list is disabled, and leads to the models", async () => {
    await open(state)
    nav("Rôles")
    const row = document.querySelector('[data-agent="assistant"]') as HTMLElement
    expect(row.textContent).toContain("Ce modèle n’a aucune variante.")
    fireEvent.click(within(row).getByRole("button", { name: "Ajouter une variante" }))
    expect(screen.getByRole("heading", { level: 1, name: "Modèles" })).toBeTruthy()
  })
})

describe("redirectsCredential", () => {
  const saved = { id: "p", base_url: "https://a.example/v1", credential: "missing", header_names: ["X-Auth"] } as AdminProvider
  const draft = { id: "p", base_url: "https://b.example/v1", header_names: ["X-Auth"] } as ProviderDraft
  it("asks before a stored header follows a new address, even without a key", () => {
    expect(redirectsCredential(draft, saved)).toBe(true)
    expect(redirectsCredential({ ...draft, base_url: saved.base_url }, saved)).toBe(false)
    expect(redirectsCredential({ ...draft, keep_headers: [] }, saved)).toBe(false)
  })
})
