// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { Admin } from "../admin"

// Discovery, disappeared models, capability sources and presets of the Administration. The shared safety behaviours
// (redirect consent, in-use refusals, revision conflicts) stay in admin.test.tsx.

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
      text: async () => JSON.stringify(reply.body ?? null),
    } as Response
  }))
}

const FLASH = "omniroute/combo/deepseek-v4-flash"
const SONNET = "omniroute/combo/claude-sonnet-5-5"
const TERRA = "omniroute/cx/gpt-5.6-terra-high"

const KNOWN = { context_window: "provider", max_output_tokens: "models_dev", supports_tools: "owner", images: "unknown", thinking: "unknown" }
const UNKNOWN = { context_window: "unknown", max_output_tokens: "unknown", supports_tools: "unknown", images: "unknown", thinking: "unknown" }

const STATE = {
  revision: 7,
  providers: [
    { id: "omniroute", label: "OmniRoute", base_url: "https://omniroute.example/v1", header_names: [], connect_timeout_ms: 5000, request_timeout_ms: 600000, catalog_format: "omniroute", proxy: true, enabled: true, credential: "stored", models: 3 },
    { id: "mistral", label: "Mistral", base_url: "https://api.mistral.ai/v1", api_key_env: "MISTRAL_API_KEY", header_names: [], connect_timeout_ms: 5000, request_timeout_ms: 600000, enabled: true, credential: "missing", models: 0 },
  ],
  models: [
    { alias: FLASH, provider: "omniroute", model: "combo/deepseek-v4-flash", api: "chat", context_window: 1000000, max_output_tokens: 128000, supports_tools: true, variants: {}, enabled: true, provider_enabled: true, used_by: ["agents.assistant"], capability_sources: KNOWN },
    { alias: SONNET, provider: "omniroute", model: "combo/claude-sonnet-5-5", api: "chat", supports_tools: false, variants: {}, enabled: true, provider_enabled: true, used_by: [], capability_sources: UNKNOWN },
    { alias: TERRA, provider: "omniroute", model: "cx/gpt-5.6-terra-high", api: "chat", context_window: 400000, supports_tools: true, variants: {}, enabled: true, provider_enabled: true, used_by: ["agents.coordinator", "workflow classer-factures"], capability_sources: { ...KNOWN, max_output_tokens: "unknown" } },
  ],
  agents: [
    { role: "assistant", model: FLASH },
    { role: "coordinator", model: TERRA },
  ],
  layers: [],
  default_agent: "assistant",
  workflow_decision: null,
  workflow_decision_default: "systemone/built-in",
  import_problem: null,
  gone_models: [{ alias: TERRA, provider: "omniroute", model: "cx/gpt-5.6-terra-high", used_by: ["agents.coordinator", "workflow classer-factures"] }],
  last_change: { revision: 7, at: "2026-12-16T09:00:00Z", actor: "owner" },
  files_in_sync: true,
}

const announce = (id: string, extra: Record<string, unknown> = {}) => ({ id, prefix: id.includes("/") ? id.split("/")[0] : id.split("-")[0], supports_tools: false, declared: false, ...extra })
const ANNOUNCED = [
  announce("combo/deepseek-v4-flash", { supports_tools: true, declared: true, context_window: 1000000 }),
  announce("combo/claude-sonnet-5-5", { declared: true }),
  announce("combo/alpha", { supports_tools: true, context_window: 64000, max_output_tokens: 8000 }),
  announce("combo/beta"),
  announce("openrouter/typesafe/jev-1.14"),
  announce("gpt-6-astra", { supports_tools: true }),
]
const DISCOVERY = { provider: "omniroute", ok: true, fetched_at: "2026-12-21T14:31:00Z", models: ANNOUNCED, new: ["combo/alpha"], gone: ["cx/gpt-5.6-terra-high"] }

// The same catalogue with its connection as a direct vendor: the one place a models.dev lookup is offered.
const DIRECT = { ...STATE, providers: STATE.providers.map((provider) => (provider.id === "omniroute" ? { ...provider, catalog_format: undefined, proxy: false } : provider)) }
const directRoute = (route: (call: Call) => Reply | undefined) => (call: Call): Reply | undefined =>
  call.path === "/api/v1/admin" ? { status: 200, body: DIRECT } : route(call)

const readState = (call: Call): Reply | undefined => (call.path === "/api/v1/admin" ? { status: 200, body: STATE } : undefined)
const discoveryRoute = (body: unknown = DISCOVERY) => (call: Call): Reply | undefined =>
  call.path === "/api/v1/admin/providers/omniroute/models" ? { status: 200, body } : call.method === "POST" && call.path === "/api/v1/admin/catalogue" ? { status: 200, body: { ...STATE, revision: 8 } } : readState(call)

beforeEach(() => { Element.prototype.getAnimations ??= () => [] })
afterEach(() => {
  // Each screen of the menu has its address: the next test starts on none.
  location.hash = ""
  cleanup()
  vi.unstubAllGlobals()
  signedOut.mockReset()
})

const nav = (label: string) => fireEvent.click(within(screen.getByRole("navigation", { name: "Administration" })).getByRole("button", { name: new RegExp(`^${label}`) }))
const catalogueWrites = () => calls.filter((call) => call.method === "POST" && call.path === "/api/v1/admin/catalogue")
const catalogueModels = () => (catalogueWrites()[0].body as { catalogue: { models: Array<Record<string, any>> } }).catalogue.models
const toast = () => document.querySelector("[data-section=admin-toast]") as HTMLElement
const group = (name: string) => document.querySelector(`[data-group="${name}"]`) as HTMLElement
const row = (id: string) => document.querySelector(`[data-discovered="${id}"]`) as HTMLElement
const tickOf = (id: string) => within(row(id)).getByRole("checkbox") as HTMLInputElement
const modelRow = (alias: string) => document.querySelector(`[data-model="${alias}"]`) as HTMLElement

async function openDiscover(route: Route = discoveryRoute()) {
  serve(route)
  render(<Admin onSignedOut={signedOut} />)
  await screen.findByText("OmniRoute")
  nav("Modèles")
  fireEvent.click(screen.getByRole("tab", { name: /^Découvrir/ }))
  await screen.findByText(/modèles · \d+ groupes?|Découverte impossible|Clé manquante/)
}

describe("Modèles › Découvrir", () => {
  it("lists the announced ids grouped by prefix, with counts, collapsible", async () => {
    await openDiscover()
    expect(calls.filter((call) => call.path === "/api/v1/admin/providers/omniroute/models")).toHaveLength(1)
    // gpt, combo, openrouter: three groups; the gone id joins its own prefix group (cx).
    expect(screen.getByText(/^6 modèles · 4 groupes · rafraîchi le 21 déc\. 2026 à \d\d:\d\d$/)).toBeTruthy()
    const combo = within(group("combo"))
    expect(combo.getByRole("button", { name: /combo/ }).textContent).toContain("4")
    const header = combo.getByRole("button", { name: /combo/ })
    expect(header.getAttribute("aria-expanded")).toBe("true")
    fireEvent.click(header)
    expect(header.getAttribute("aria-expanded")).toBe("false")
    expect(row("combo/alpha")).toBeNull()
    fireEvent.click(header)
    expect(row("combo/alpha")).toBeTruthy()
    expect(row("combo/deepseek-v4-flash")).toBeTruthy()
  })

  it("searches ids, and says when nothing matches", async () => {
    await openDiscover()
    fireEvent.change(screen.getByLabelText("Chercher un modèle"), { target: { value: "alpha" } })
    expect(row("combo/alpha")).toBeTruthy()
    expect(row("combo/beta")).toBeNull()
    fireEvent.change(screen.getByLabelText("Chercher un modèle"), { target: { value: "zzz" } })
    expect(screen.getByText(/Aucun modèle ne correspond/)).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Effacer la recherche et les filtres" }))
    expect(row("combo/beta")).toBeTruthy()
  })

  it("filters on selected, new, gone and tools, and offers no filter the data cannot back", async () => {
    await openDiscover()
    const chips = within(screen.getByRole("group", { name: "Filtres" }))
    expect(chips.getAllByRole("button").map((chip) => chip.textContent)).toEqual(["Déjà sélectionnés3", "Nouveaux1", "Disparus1", "Outils3"])
    expect(chips.queryByRole("button", { name: /Images/ })).toBeNull()
    fireEvent.click(chips.getByRole("button", { name: /^Nouveaux/ }))
    expect(row("combo/alpha")).toBeTruthy()
    expect(row("combo/beta")).toBeNull()
    fireEvent.click(chips.getByRole("button", { name: /^Nouveaux/ }))
    fireEvent.click(chips.getByRole("button", { name: /^Outils/ }))
    expect(row("gpt-6-astra")).toBeTruthy()
    expect(row("combo/beta")).toBeNull()
    fireEvent.click(chips.getByRole("button", { name: /^Outils/ }))
    fireEvent.click(chips.getByRole("button", { name: /^Disparus/ }))
    expect(row("cx/gpt-5.6-terra-high")).toBeTruthy()
    expect(row("gpt-6-astra")).toBeNull()
    fireEvent.click(chips.getByRole("button", { name: /^Déjà sélectionnés/ }))
    expect(row("combo/deepseek-v4-flash")).toBeTruthy()
  })

  it("marks new and gone ids with a badge, and treats a first listing (everything new) as no news", async () => {
    await openDiscover()
    expect(within(row("combo/alpha")).getByText("Nouveau")).toBeTruthy()
    expect(within(row("cx/gpt-5.6-terra-high")).getByText("Disparu")).toBeTruthy()
    expect(within(row("combo/beta")).queryByText("Nouveau")).toBeNull()
    cleanup()
    location.hash = ""
    await openDiscover(discoveryRoute({ ...DISCOVERY, new: ANNOUNCED.map((model) => model.id), gone: [] }))
    expect(screen.queryByText("Nouveau")).toBeNull()
    expect(screen.queryByText("Votre sélection a été conservée.")).toBeNull()
  })

  it("adds the ticked ids to the draft and saves them through the catalogue save, with what the provider announced", async () => {
    await openDiscover()
    fireEvent.click(tickOf("combo/alpha"))
    expect(screen.getByText(/4 modèles de OmniRoute dans la sélection · 4 au total/)).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer les fournisseurs et les modèles" }))
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    const alpha = catalogueModels().find((model) => model.model === "combo/alpha")!
    expect(alpha).toMatchObject({ provider: "omniroute", api: "chat", enabled: true, context_window: 64000, max_output_tokens: 8000, supports_tools: true })
    expect(alpha.capability_sources).toEqual({ context_window: "provider", max_output_tokens: "provider", supports_tools: "provider" })
    // The beta announcement carries nothing: it stays unknown, never "no tools".
    expect(catalogueModels().some((model) => model.model === "combo/beta")).toBe(false)
  })

  it("lets the owner say what a ticked model is for, so a decision model can be assigned", async () => {
    await openDiscover()
    const jev = "openrouter/typesafe/jev-1.14"
    // The provider announces no API type: it is asked only for a selected model, and never guessed.
    expect(within(row(jev)).queryByRole("combobox")).toBeNull()
    fireEvent.click(tickOf(jev))
    const type = within(row(jev)).getByRole("combobox", { name: `Type d’API de ${jev}` }) as HTMLSelectElement
    expect(type.value).toBe("chat")
    fireEvent.change(type, { target: { value: "systemone" } })
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer les fournisseurs et les modèles" }))
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    expect(catalogueModels().find((model) => model.model === jev)).toMatchObject({ provider: "omniroute", api: "systemone", enabled: true })
  })

  it("refuses to change the type of a model a role still names, and says who", async () => {
    await openDiscover()
    const id = "combo/deepseek-v4-flash"
    const type = within(row(id)).getByRole("combobox", { name: `Type d’API de ${id}` }) as HTMLSelectElement
    fireEvent.change(type, { target: { value: "systemone" } })
    expect(toast().textContent).toMatch(/Utilisé comme Chat par .+ : changez d’abord ces rôles\./)
    expect(type.value).toBe("chat")
    expect(screen.queryByRole("button", { name: "Enregistrer les fournisseurs et les modèles" })).toBeNull()
  })

  it("never invents a capability the provider did not announce", async () => {
    await openDiscover()
    fireEvent.click(tickOf("combo/beta"))
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer les fournisseurs et les modèles" }))
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    const beta = catalogueModels().find((model) => model.model === "combo/beta")!
    expect("supports_tools" in beta).toBe(false)
    expect(beta.capability_sources).toBeUndefined()
  })

  it("selects a whole group at once, and unticks it again", async () => {
    await openDiscover()
    const bulk = within(group("combo")).getByRole("checkbox", { name: "Sélectionner tout le groupe combo" }) as HTMLInputElement
    fireEvent.click(bulk)
    expect(tickOf("combo/alpha").checked).toBe(true)
    expect(tickOf("combo/beta").checked).toBe(true)
    expect(bulk.checked).toBe(true)
    fireEvent.click(bulk)
    expect(tickOf("combo/beta").checked).toBe(false)
  })

  it("refuses to untick a model a role still names, and says who", async () => {
    await openDiscover()
    fireEvent.click(tickOf("combo/deepseek-v4-flash"))
    expect(toast().textContent).toContain(`${FLASH} est utilisé par rôle Assistant (défaut) : réattribuez ces usages avant de le retirer.`)
    expect(tickOf("combo/deepseek-v4-flash").checked).toBe(true)
    expect(screen.queryByRole("button", { name: "Enregistrer les fournisseurs et les modèles" })).toBeNull()
  })

  it("shows the first 20 ids of a group, then the others on request", async () => {
    const many = Array.from({ length: 25 }, (_, at) => announce(`bulk/m${String(at).padStart(2, "0")}`))
    await openDiscover(discoveryRoute({ ...DISCOVERY, models: [...ANNOUNCED, ...many], new: [], gone: [] }))
    const bulk = within(group("bulk"))
    expect(group("bulk").querySelectorAll("[data-discovered]")).toHaveLength(20)
    expect(row("bulk/m24")).toBeNull()
    fireEvent.click(bulk.getByRole("button", { name: "Afficher les 5 autres" }))
    expect(group("bulk").querySelectorAll("[data-discovered]")).toHaveLength(25)
    expect(bulk.queryByRole("button", { name: /Afficher les/ })).toBeNull()
  })

  it("refreshes while keeping the selection, and shows what changed", async () => {
    let round = 0
    await openDiscover((call) => {
      if (call.path !== "/api/v1/admin/providers/omniroute/models") return discoveryRoute()(call)
      round += 1
      return round === 1
        ? { status: 200, body: DISCOVERY }
        : { status: 200, body: { ...DISCOVERY, models: [...ANNOUNCED.filter((model) => model.id !== "combo/beta"), announce("combo/gamma")], new: ["combo/gamma"], gone: ["combo/beta"] } }
    })
    fireEvent.click(tickOf("combo/alpha"))
    fireEvent.click(screen.getByRole("button", { name: /Rafraîchir/ }))
    expect(await screen.findByText("1 nouveau, 1 disparu.")).toBeTruthy()
    expect(screen.getByText("Votre sélection a été conservée.")).toBeTruthy()
    expect(tickOf("combo/alpha").checked).toBe(true)
    expect(within(row("combo/gamma")).getByText("Nouveau")).toBeTruthy()
    expect(within(row("combo/beta")).getByText("Disparu")).toBeTruthy()
    // Only the discovery read was repeated: nothing was written.
    expect(catalogueWrites()).toHaveLength(0)
    fireEvent.click(screen.getByRole("button", { name: "Voir les disparus" }))
    expect(row("combo/beta")).toBeTruthy()
    expect(row("combo/gamma")).toBeNull()
  })

  it("says why a connection cannot be listed, and writes nothing", async () => {
    await openDiscover((call) => (call.path === "/api/v1/admin/providers/omniroute/models"
      ? { status: 200, body: { provider: "omniroute", ok: false, status: 401, error: "Unauthorized", models: [], new: [], gone: [] } }
      : readState(call)))
    expect(screen.getByText("Découverte impossible : 401 Unauthorized")).toBeTruthy()
    expect(screen.getByRole("button", { name: "Voir le fournisseur" })).toBeTruthy()
    expect(catalogueWrites()).toHaveLength(0)
  })

  it("does not ask a connection without a key for its list", async () => {
    await openDiscover()
    fireEvent.click(screen.getByRole("radio", { name: "Mistral" }))
    const discover = within(document.querySelector("[data-section=discover]") as HTMLElement)
    expect(discover.getByText("Clé manquante")).toBeTruthy()
    expect(screen.getByText(/Mistral n’a pas de clé : impossible de demander sa liste de modèles/)).toBeTruthy()
    expect(calls.some((call) => call.path.includes("/providers/mistral/models"))).toBe(false)
    fireEvent.click(screen.getByRole("button", { name: "Ajouter la clé" }))
    expect(screen.getByRole("heading", { level: 1, name: "Fournisseurs" })).toBeTruthy()
  })
})

describe("Modèles disparus mais encore utilisés", () => {
  it("raises a top-of-page alert, a badge in the sub-navigation and a red row naming who uses the model", async () => {
    serve(discoveryRoute())
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute")
    expect(within(screen.getByRole("navigation", { name: "Administration" })).getByRole("button", { name: /^Modèles/ }).textContent).toContain("1")
    nav("Modèles")
    const alert = document.querySelector("[data-section=gone-alert]") as HTMLElement
    expect(alert.getAttribute("role")).toBe("alert")
    expect(alert.textContent).toContain("Un modèle a disparu de OmniRoute mais reste utilisé.")
    expect(alert.textContent).toContain("cx/gpt-5.6-terra-high")
    expect(alert.textContent).toContain("Coordinateur")
    expect(alert.textContent).toContain("Leurs appels échoueront.")
    const red = modelRow(TERRA)
    expect(red.getAttribute("data-tone")).toBe("bad")
    expect(within(red).getByText("Disparu")).toBeTruthy()
    expect(red.textContent).toContain("Disparu — encore utilisé par :")
    expect(within(red).getByRole("link", { name: "classer-factures" }).getAttribute("href")).toBe("#workflows/classer-factures")
    // The replacement is offered on the alert and on the row; which model replaces is never suggested here (see replace.test.tsx).
    expect(screen.getAllByRole("button", { name: "Remplacer par…" })).toHaveLength(2)
    expect(screen.queryByText(/Remplacer par .*combo\//)).toBeNull()
  })

  it("opens the row from the alert", async () => {
    serve(discoveryRoute())
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute")
    nav("Modèles")
    fireEvent.click(screen.getByRole("button", { name: "Voir la ligne" }))
    expect(screen.getByRole("complementary", { name: "Détail de cx/gpt-5.6-terra-high" })).toBeTruthy()
  })

  it("keeps the model on request as an acknowledgement of this page only: nothing is written", async () => {
    serve(discoveryRoute())
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute")
    nav("Modèles")
    fireEvent.click(within(modelRow(TERRA)).getByRole("button", { name: "Garder quand même" }))
    expect(modelRow(TERRA).getAttribute("data-tone")).toBe("warn")
    expect(modelRow(TERRA).textContent).toContain("Disparu — gardé à votre demande.")
    expect(document.querySelector("[data-section=gone-alert]")).toBeNull()
    expect(screen.getByText(/est gardé malgré sa disparition/)).toBeTruthy()
    expect(calls.every((call) => call.method === "GET")).toBe(true)
    expect(screen.queryByRole("button", { name: "Enregistrer les fournisseurs et les modèles" })).toBeNull()
  })

  it("says nothing when the missing model is not used", async () => {
    serve((call) => (call.path === "/api/v1/admin"
      ? { status: 200, body: { ...STATE, gone_models: [{ ...STATE.gone_models[0], used_by: [] }] } }
      : undefined))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute")
    nav("Modèles")
    expect(document.querySelector("[data-section=gone-alert]")).toBeNull()
    expect(within(modelRow(TERRA)).getByText("Disparu")).toBeTruthy()
    expect(modelRow(TERRA).textContent).not.toContain("encore utilisé par")
  })

  it("flags the role that names a model its provider no longer announces", async () => {
    serve(readState)
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute")
    nav("Rôles")
    expect(within(document.querySelector('[data-agent="coordinator"]') as HTMLElement).getByText("Disparu de OmniRoute")).toBeTruthy()
  })
})

describe("Capacités et leur source", () => {
  const open = async (alias: string, route: Route = readState) => {
    serve(route)
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute")
    nav("Modèles")
    fireEvent.click(within(modelRow(alias)).getByRole("button", { name: /./ }))
    return within(screen.getByRole("complementary", { name: /Détail de/ }))
  }
  const source = (key: string) => (document.querySelector(`[data-capability="${key}"] [data-source]`) as HTMLElement).textContent

  it("names where each value comes from: provider, models.dev, the owner, or unknown", async () => {
    await open(FLASH)
    expect(source("context_window")).toBe("fournisseur")
    expect(source("max_output_tokens")).toBe("models.dev")
    expect(source("supports_tools")).toBe("saisi par vous")
    expect(source("images")).toBe("inconnu")
    expect(source("thinking")).toBe("inconnu")
    expect(screen.queryByRole("button", { name: "Compléter" })).toBeTruthy()
  })

  it("shows every value of a proxy alias as unknown, explains why, and offers to complete it but not to look it up", async () => {
    const detail = await open(SONNET)
    for (const key of ["context_window", "max_output_tokens", "supports_tools", "images", "thinking"]) expect(source(key)).toBe("inconnu")
    expect(detail.getByText(/impossible de savoir quel modèle il cache, donc rien n’est deviné/)).toBeTruthy()
    expect(detail.getByText(/Ses capacités sont saisies par vous/)).toBeTruthy()
    expect(detail.getByRole("button", { name: "Compléter" })).toBeTruthy()
    expect(detail.queryByRole("button", { name: "Chercher sur models.dev" })).toBeNull()
    expect(calls.some((call) => call.path.endsWith("/capability-suggestion"))).toBe(false)
  })

  const unsized = (call: Call): Reply | undefined => call.path === "/api/v1/personas/coordinator/models"
    ? { status: 200, body: { models: [{ name: SONNET, disabled_reason: "model context window unavailable" }, { name: FLASH, disabled_reason: null }] } } : readState(call)

  it("shows a model whose context size nobody states, and says what it prevents and where to find it", async () => {
    const detail = await open(SONNET, unsized)
    expect(await within(modelRow(SONNET)).findByText("Taille du contexte inconnue")).toBeTruthy()
    expect(within(modelRow(FLASH)).queryByText("Taille du contexte inconnue")).toBeNull()
    expect(detail.getByText("Taille du contexte inconnue : aucune conversation ne peut utiliser ce modèle.")).toBeTruthy()
    expect(detail.getByText(/Serveur local : c’est celle avec laquelle vous l’avez lancé/)).toBeTruthy()
    fireEvent.change(detail.getByLabelText("Contexte"), { target: { value: "128000" } })
    expect(document.querySelector("[data-section=context-missing]")).toBeNull()
    expect(within(modelRow(SONNET)).queryByText("Taille du contexte inconnue")).toBeNull()
  })

  it("marks no model when its provider gives the size at each start, or when the host cannot say", async () => {
    await open(SONNET)
    expect(source("context_window")).toBe("inconnu")
    expect(screen.queryByText("Taille du contexte inconnue")).toBeNull()
  })

  it("opens a model on its size from the address a refused message gives", async () => {
    location.hash = `#administration/modeles/${encodeURIComponent(SONNET)}`
    serve(unsized)
    render(<Admin onSignedOut={signedOut} />)
    const detail = within(await screen.findByRole("complementary", { name: "Détail de combo/claude-sonnet-5-5" }))
    await waitFor(() => expect(document.activeElement).toBe(detail.getByLabelText("Contexte")))
  })

  it("leaves « Découvrir » for the list when an address asks for a model's size", async () => {
    await openDiscover()
    await act(async () => { location.hash = `#administration/modeles/${encodeURIComponent(SONNET)}`; window.dispatchEvent(new HashChangeEvent("hashchange")) })
    const detail = within(await screen.findByRole("complementary", { name: "Détail de combo/claude-sonnet-5-5" }))
    expect(document.activeElement).toBe(detail.getByLabelText("Contexte"))
  })

  it("offers the models.dev lookup on a direct connection, with no proxy line", async () => {
    const detail = await open(SONNET, directRoute(readState))
    expect(detail.getByRole("button", { name: "Chercher sur models.dev" })).toBeTruthy()
    expect(detail.queryByText(/Ses capacités sont saisies par vous/)).toBeNull()
    expect(detail.queryByText(/impossible de savoir quel modèle il cache/)).toBeNull()
  })

  it("makes the owner the source of a value they type, and sends it so", async () => {
    const detail = await open(SONNET, discoveryRoute())
    fireEvent.click(detail.getByRole("button", { name: "Compléter" }))
    expect(document.activeElement).toBe(detail.getByLabelText("Contexte"))
    fireEvent.change(detail.getByLabelText("Contexte"), { target: { value: "200000" } })
    expect(source("context_window")).toBe("saisi par vous")
    expect(source("max_output_tokens")).toBe("inconnu")
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer les fournisseurs et les modèles" }))
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    const sonnet = catalogueModels().find((model) => model.model === "combo/claude-sonnet-5-5")!
    expect(sonnet.context_window).toBe(200000)
    expect(sonnet.capability_sources).toEqual({ context_window: "owner" })
    // The value nobody gave stays absent: unknown is never saved as "no".
    expect("supports_tools" in sonnet).toBe(false)
  })

  it("sends back, untouched, what a save did not edit: unknown stays absent and known sources are kept", async () => {
    await open(FLASH, discoveryRoute())
    fireEvent.click(screen.getByRole("switch", { name: `Modèle ${SONNET} activé` }))
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer les fournisseurs et les modèles" }))
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    const models = catalogueModels()
    const flash = models.find((model) => model.model === "combo/deepseek-v4-flash")!
    expect(flash.capability_sources).toEqual({ context_window: "provider", max_output_tokens: "models_dev", supports_tools: "owner" })
    expect("supports_tools" in models.find((model) => model.model === "combo/claude-sonnet-5-5")!).toBe(false)
  })

  const suggestion = { context_window: 200000, max_output_tokens: 64000, supports_tools: true, images: true, capability_sources: { context_window: "models_dev", max_output_tokens: "models_dev", supports_tools: "models_dev", images: "models_dev" } }
  const lookupRoute = (reply: Reply = { status: 200, body: suggestion }) => (call: Call): Reply | undefined =>
    call.method === "POST" && call.path.endsWith("/capability-suggestion") ? reply : directRoute(discoveryRoute())(call)

  it("looks a model up on models.dev, shows the proposal, and writes nothing until it is accepted", async () => {
    const detail = await open(SONNET, lookupRoute())
    fireEvent.click(detail.getByRole("button", { name: "Chercher sur models.dev" }))
    const proposal = within(await screen.findByRole("region", { name: "Proposition de models.dev" }))
    expect(proposal.getByText(/200 000/)).toBeTruthy()
    expect(proposal.getByText(/64 000/)).toBeTruthy()
    const ask = calls.find((call) => call.path.endsWith("/capability-suggestion"))!
    expect(decodeURIComponent(ask.path)).toBe(`/api/v1/admin/models/${SONNET}/capability-suggestion`)
    expect(ask.headers["x-assistant-request"]).toBe("1")
    expect(catalogueWrites()).toHaveLength(0)
    // Still unknown on the page: a proposal is not a value.
    expect(source("context_window")).toBe("inconnu")
    fireEvent.click(proposal.getByRole("button", { name: "Accepter" }))
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    const sonnet = catalogueModels().find((model) => model.model === "combo/claude-sonnet-5-5")!
    expect(sonnet).toMatchObject({ context_window: 200000, max_output_tokens: 64000, supports_tools: true, images: true })
    expect(sonnet.capability_sources).toEqual({ context_window: "models_dev", max_output_tokens: "models_dev", supports_tools: "models_dev", images: "models_dev" })
    await waitFor(() => expect(toast().textContent).toMatch(/Enregistré/))
    expect(screen.queryByRole("region", { name: "Proposition de models.dev" })).toBeNull()
  })

  it("saves only the accepted values: another model's unsaved edit is not sent and stays in the draft", async () => {
    const detail = await open(FLASH, lookupRoute())
    fireEvent.change(detail.getByLabelText("Contexte"), { target: { value: "123456" } })
    fireEvent.click(within(modelRow(SONNET)).getByRole("button", { name: /./ }))
    const sonnet = within(screen.getByRole("complementary", { name: /Détail de/ }))
    fireEvent.click(sonnet.getByRole("button", { name: "Chercher sur models.dev" }))
    fireEvent.click(within(await screen.findByRole("region", { name: "Proposition de models.dev" })).getByRole("button", { name: "Accepter" }))
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    expect((catalogueWrites()[0].body as { revision: number }).revision).toBe(7)
    // What the file held, plus what was accepted: the unsaved 123456 is nowhere in the document.
    expect(catalogueModels().find((model) => model.model === "combo/deepseek-v4-flash")!.context_window).toBe(1000000)
    expect(catalogueModels().find((model) => model.model === "combo/claude-sonnet-5-5")).toMatchObject({ context_window: 200000, supports_tools: true })
    await waitFor(() => expect(toast().textContent).toMatch(/Enregistré/))
    // The edit is still pending: the save bar is up and the field still holds it.
    expect(document.querySelector('[data-section="catalogue-save-bar"]')).not.toBeNull()
    fireEvent.click(within(modelRow(FLASH)).getByRole("button", { name: /./ }))
    expect((within(screen.getByRole("complementary", { name: /Détail de/ })).getByLabelText("Contexte") as HTMLInputElement).value).toBe("123456")
  })

  it("drops a proposal on « Ignorer », writing nothing", async () => {
    const detail = await open(SONNET, lookupRoute())
    fireEvent.click(detail.getByRole("button", { name: "Chercher sur models.dev" }))
    fireEvent.click(within(await screen.findByRole("region", { name: "Proposition de models.dev" })).getByRole("button", { name: "Ignorer" }))
    expect(screen.queryByRole("region", { name: "Proposition de models.dev" })).toBeNull()
    expect(source("context_window")).toBe("inconnu")
    expect(catalogueWrites()).toHaveLength(0)
  })

  it("never overwrites a value that is already known with a proposal", async () => {
    const detail = await open(FLASH, lookupRoute({ status: 200, body: { ...suggestion, context_window: 5, images: true, capability_sources: { context_window: "models_dev", images: "models_dev" } } }))
    fireEvent.click(detail.getByRole("button", { name: "Chercher sur models.dev" }))
    const proposal = within(await screen.findByRole("region", { name: "Proposition de models.dev" }))
    expect(proposal.queryByText(/Contexte/)).toBeNull()
    expect(proposal.getByText(/Images/)).toBeTruthy()
    fireEvent.click(proposal.getByRole("button", { name: "Accepter" }))
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    const flash = catalogueModels().find((model) => model.model === "combo/deepseek-v4-flash")!
    expect(flash.context_window).toBe(1000000)
    expect(flash.capability_sources.context_window).toBe("provider")
    expect(flash.images).toBe(true)
    expect(flash.capability_sources.images).toBe("models_dev")
  })

  it.each([
    [404, "not_found", "models.dev ne connaît pas cet identifiant : rien n’est proposé."],
    [404, "no_match", "models.dev ne trouve aucun modèle sans ambiguïté pour cet identifiant : rien n’est proposé. Saisissez ses capacités vous-même."],
    [422, "proxy_alias", "Cet identifiant est un alias de proxy : models.dev ne peut pas savoir quel modèle il cache. Saisissez ses capacités vous-même."],
    [503, "models_dev", "models.dev est injoignable pour le moment : réessayez plus tard."],
  ])("says so when models.dev answers %s %s", async (status, code, message) => {
    const detail = await open(SONNET, lookupRoute({ status, problem: true, body: { code } }))
    fireEvent.click(detail.getByRole("button", { name: "Chercher sur models.dev" }))
    expect(await screen.findByText(message)).toBeTruthy()
    expect(catalogueWrites()).toHaveLength(0)
  })
})

describe("Fournisseurs › Ajouter un fournisseur", () => {
  const PRESETS = [
    { id: "openai", label: "OpenAI", protocol: "openai", api: "chat", base_url: "https://api.openai.com/v1", api_key_env: "OPENAI_API_KEY", proxy: false },
    { id: "anthropic", label: "Anthropic", protocol: "anthropic", api: "chat", base_url: "https://api.anthropic.com/v1", api_key_env: "ANTHROPIC_API_KEY", proxy: false },
    { id: "omniroute", label: "OmniRoute", protocol: "openai", api: "chat", base_url: "http://localhost:20128/v1", catalog_format: "omniroute", proxy: true },
    { id: "litellm", label: "LiteLLM", protocol: "openai", api: "chat", base_url: "http://localhost:4000", proxy: true },
    { id: "custom", label: "Compatible OpenAI (personnalisé)", protocol: "openai", api: "chat", base_url: "", api_key_env: "CUSTOM_API_KEY", proxy: false },
  ]
  const presetsRoute = (call: Call): Reply | undefined => (call.path === "/api/v1/admin/presets" ? { status: 200, body: PRESETS } : readState(call))
  const start = async (route: Route = presetsRoute) => {
    serve(route)
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute")
    fireEvent.click(screen.getByRole("button", { name: "Ajouter un fournisseur" }))
    return within(await screen.findByRole("region", { name: "Choisir un fournisseur" }))
  }
  const lastField = (name: string) => [...document.querySelectorAll(`[data-provider-${name}]`)].at(-1) as HTMLInputElement

  it("starts from the presets: nothing is added until one is picked", async () => {
    const picker = await start()
    expect(picker.getAllByRole("button").map((button) => button.textContent)).toEqual(expect.arrayContaining(["OpenAIhttps://api.openai.com/v1"]))
    expect(document.querySelectorAll("[data-provider]")).toHaveLength(2)
    expect(calls.filter((call) => call.path === "/api/v1/admin/presets")).toHaveLength(1)
    fireEvent.click(picker.getByRole("button", { name: "Annuler" }))
    expect(screen.queryByRole("region", { name: "Choisir un fournisseur" })).toBeNull()
    expect(screen.queryByRole("button", { name: "Enregistrer les fournisseurs et les modèles" })).toBeNull()
  })

  it("pre-fills the name, the address and the key variable of the picked preset, and keeps the redirect consent", async () => {
    const picker = await start()
    fireEvent.click(picker.getByRole("button", { name: /^OpenAI/ }))
    expect(lastField("id").value).toBe("openai")
    expect(lastField("label").value).toBe("OpenAI")
    expect(lastField("url").value).toBe("https://api.openai.com/v1")
    expect(lastField("env").value).toBe("OPENAI_API_KEY")
    expect(await screen.findByText("Une clé utilisable serait envoyée ailleurs")).toBeTruthy()
    expect(screen.queryByRole("region", { name: "Choisir un fournisseur" })).toBeNull()
  })

  it("carries the OmniRoute catalogue format of its preset and says when the native protocol is not spoken", async () => {
    const picker = await start()
    expect(picker.getByText(/Protocole natif Anthropic/)).toBeTruthy()
    expect(picker.queryAllByText(/Protocole natif/)).toHaveLength(1)
    fireEvent.click(picker.getByRole("button", { name: /^OmniRoute/ }))
    // « omniroute » already exists: the new connection gets a free identifier.
    expect(lastField("id").value).toBe("omniroute-2")
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer les fournisseurs et les modèles" }))
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    const written = (catalogueWrites()[0].body as { catalogue: { providers: Record<string, Record<string, unknown>> } }).catalogue.providers
    expect(written["omniroute-2"].catalog_format).toBe("omniroute")
    expect(written["omniroute-2"].base_url).toBe("http://localhost:20128/v1")
    expect(written["omniroute-2"].api_key_env).toBeUndefined()
    expect(written["omniroute-2"].proxy).toBe(true)
  })

  const addedFromPreset = async (label: RegExp) => {
    const picker = await start()
    fireEvent.click(picker.getByRole("button", { name: label }))
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer les fournisseurs et les modèles" }))
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    const providers = (catalogueWrites()[0].body as { catalogue: { providers: Record<string, Record<string, unknown>> } }).catalogue.providers
    return providers
  }

  it("sends the proxy flag of a proxy preset that has no catalogue format of its own", async () => {
    const providers = await addedFromPreset(/^LiteLLM/)
    expect(providers.litellm.proxy).toBe(true)
    expect("catalog_format" in providers.litellm).toBe(false)
    expect(providers.litellm.base_url).toBe("http://localhost:4000")
  })

  it("sends neither a proxy flag nor a catalogue format for a plain vendor preset", async () => {
    const providers = await addedFromPreset(/^OpenAI/)
    expect(providers.openai.base_url).toBe("https://api.openai.com/v1")
    expect(providers.openai.api_key_env).toBe("OPENAI_API_KEY")
    expect("proxy" in providers.openai).toBe(false)
    expect("catalog_format" in providers.openai).toBe(false)
  })

  it("keeps the blank form for the custom connection", async () => {
    const picker = await start()
    fireEvent.click(picker.getByRole("button", { name: /^Compatible OpenAI \(personnalisé\)/ }))
    expect(lastField("id").value).toBe("")
    expect(lastField("url").value).toBe("")
    expect(lastField("env").value).toBe("")
  })

  it("falls back to the blank form when the presets cannot be read", async () => {
    serve(readState)
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute")
    fireEvent.click(screen.getByRole("button", { name: "Ajouter un fournisseur" }))
    const picker = within(await screen.findByRole("region", { name: "Choisir un fournisseur" }))
    expect(await picker.findByText(/Les modèles de configuration n’ont pas pu être lus/)).toBeTruthy()
    fireEvent.click(picker.getByRole("button", { name: "Formulaire vide" }))
    expect(lastField("id").value).toBe("")
  })
})
