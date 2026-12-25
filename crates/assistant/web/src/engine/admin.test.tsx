// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { Admin } from "./admin"

type Call = { method: string; path: string; body: unknown; headers: Record<string, string> }
let calls: Call[] = []
const signedOut = vi.fn()

type Reply = { status: number; body?: unknown; problem?: boolean }
type Route = (call: Call) => Reply | undefined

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

const STATE = {
  revision: 7,
  providers: [
    { id: "omniroute", label: "OmniRoute du homelab", base_url: "https://omniroute.example/v1", api_key_env: "ASSISTANT_OMNIROUTE_KEY", header_names: ["X-Title"], connect_timeout_ms: 5000, request_timeout_ms: 600000, catalog_format: "omniroute", enabled: true, credential: "stored", models: 1 },
  ],
  models: [
    { alias: "omniroute/combo/deepseek-v4-flash", provider: "omniroute", model: "combo/deepseek-v4-flash", api: "chat", context_window: 1000000, max_output_tokens: 128000, max_message_tokens: 4000, supports_tools: true, supports_parallel_tool_calls: false, thinking: "medium", reasoning_history: "omit", variants: { high: { reasoning_effort: "high" } }, default_variant: "high", enabled: true, provider_enabled: true, used_by: ["agents.assistant"] },
    { alias: "omniroute/openrouter/typesafe/jev-1.14", provider: "omniroute", model: "openrouter/typesafe/jev-1.14", api: "systemone", supports_tools: false, variants: {}, enabled: true, provider_enabled: true, used_by: ["layers.instinct"] },
  ],
  agents: [{ role: "assistant", model: "omniroute/combo/deepseek-v4-flash", variant: "high" }],
  layers: [{ role: "instinct", model: "omniroute/openrouter/typesafe/jev-1.14" }],
  default_agent: "assistant",
  last_change: { revision: 7, at: "2026-12-16T09:00:00Z", actor: "owner" },
  files_in_sync: true,
}

const readState = (call: Call): Reply | undefined => (call.path === "/api/v1/admin" ? { status: 200, body: STATE } : undefined)

beforeEach(() => { Element.prototype.getAnimations ??= () => [] })

afterEach(() => {
  // Each screen of the menu has its address: the next test starts on none.
  location.hash = ""
  cleanup()
  vi.unstubAllGlobals()
  signedOut.mockReset()
})

const SAVE_CATALOGUE = "Enregistrer les fournisseurs et les modèles"
const unused = { ...STATE, models: STATE.models.map((model) => ({ ...model, used_by: [] })) }

const nav = (label: string) => fireEvent.click(within(screen.getByRole("navigation", { name: "Administration" })).getByRole("button", { name: new RegExp(`^${label}`) }))
const editProvider = () => fireEvent.click(screen.getByRole("button", { name: /Modifier/ }))
const providerField = (name: string) => document.querySelector(`[data-provider-${name}]`) as HTMLInputElement
/** Renames the connection: the smallest edit that makes the catalogue draft differ from what is stored. */
const rename = (value = "Autre nom") => {
  editProvider()
  fireEvent.change(providerField("label"), { target: { value } })
}
const saveCatalogue = () => fireEvent.click(screen.getByRole("button", { name: SAVE_CATALOGUE }))
const catalogueWrites = () => calls.filter((call) => call.method === "POST" && call.path === "/api/v1/admin/catalogue")
const assignmentWrites = () => calls.filter((call) => call.method === "POST" && call.path === "/api/v1/admin/assignments")
const toast = () => document.querySelector("[data-section=admin-toast]") as HTMLElement
const catalogueBody = () => catalogueWrites()[0].body as { catalogue: { providers: Record<string, Record<string, unknown>>; models: Array<Record<string, unknown>> }; confirm_redirect: boolean; confirm_import: boolean }

describe("the administration shell", () => {
  it("switches between the screens from the sub-navigation, and offers no other", async () => {
    serve(readState)
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    const menu = within(screen.getByRole("navigation", { name: "Administration" }))
    expect(menu.getAllByRole("button").map((button) => button.textContent?.replace(/\d+$/, ""))).toEqual(["Fournisseurs", "Modèles", "Rôles", "Secrets", "Droits", "Serveurs MCP", "Agents extérieurs", "Appareils", "Connexion", "Données de côté", "Réglages", "Mises à jour"])
    expect(menu.getByRole("button", { name: /^Fournisseurs/ }).getAttribute("aria-current")).toBe("page")
    for (const title of ["Modèles", "Rôles", "Secrets", "Droits", "Appareils", "Réglages", "Mises à jour", "Fournisseurs"]) {
      nav(title)
      expect(screen.getByRole("heading", { level: 1, name: title })).toBeTruthy()
      expect(menu.getByRole("button", { name: new RegExp(`^${title}`) }).getAttribute("aria-current")).toBe("page")
    }
  })

  it("says nothing of the settings' last writing under the data set aside", async () => {
    serve((call) => (call.path === "/api/v1/admin" ? { status: 200, body: { ...STATE, last_change: { revision: 3, at: "2026-12-24T10:00:00Z" } } } : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    expect(document.querySelector("[data-section=admin-last-change]")).toBeTruthy()
    nav("Données de côté")
    expect(document.querySelector("[data-section=admin-last-change]")).toBeNull()
  })

  it("opens the devices from their own address", async () => {
    location.hash = "#administration/appareils"
    try {
      serve(readState)
      render(<Admin onSignedOut={signedOut} />)
      expect(await screen.findByRole("heading", { level: 1, name: "Appareils" })).toBeTruthy()
    } finally { location.hash = "" }
  })

  it("shows a skeleton while the first read is pending", () => {
    vi.stubGlobal("fetch", vi.fn(() => new Promise(() => {})))
    render(<Admin onSignedOut={signedOut} />)
    expect(screen.getByRole("status", { name: "Administration" }).getAttribute("aria-busy")).toBe("true")
    expect(screen.queryByRole("navigation", { name: "Administration" })).toBeNull()
  })

  it("names a read that failed, writes nothing, and retries on request", async () => {
    let attempts = 0
    serve((call) => {
      if (call.path !== "/api/v1/admin") return undefined
      attempts += 1
      return attempts === 1 ? { status: 500, problem: true, body: { code: "config_unreadable" } } : { status: 200, body: STATE }
    })
    render(<Admin onSignedOut={signedOut} />)
    expect(await screen.findByText("Impossible de lire la configuration")).toBeTruthy()
    expect(screen.getByText("config_unreadable")).toBeTruthy()
    expect(calls.every((call) => call.method === "GET")).toBe(true)
    fireEvent.click(screen.getByRole("button", { name: /Réessayer/ }))
    expect(await screen.findByText("OmniRoute du homelab")).toBeTruthy()
    expect(attempts).toBe(2)
  })

  it("signs the browser out when the session is gone", async () => {
    serve(() => ({ status: 401, problem: true, body: { code: "unauthenticated" } }))
    render(<Admin onSignedOut={signedOut} />)
    await waitFor(() => expect(signedOut).toHaveBeenCalled())
  })

  it("warns when the runtime's files no longer match the stored document", async () => {
    serve((call) => (call.path === "/api/v1/admin" ? { status: 200, body: { ...STATE, files_in_sync: false } } : undefined))
    render(<Admin onSignedOut={signedOut} />)
    expect(await screen.findByText(/ne correspondent plus au document enregistré/)).toBeTruthy()
  })

  it("counts what needs a look in the sub-navigation: connections without a key, roles on an unusable model", async () => {
    serve((call) => (call.path === "/api/v1/admin"
      ? { status: 200, body: { ...STATE, providers: [{ ...STATE.providers[0], credential: "missing" }], models: STATE.models.map((model) => ({ ...model, enabled: model.api !== "chat" ? model.enabled : false })) } }
      : undefined))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    const menu = within(screen.getByRole("navigation", { name: "Administration" }))
    expect(menu.getByRole("button", { name: /^Fournisseurs/ }).textContent).toContain("1")
    expect(menu.getByRole("button", { name: /^Rôles/ }).textContent).toContain("1")
    expect(menu.getByRole("button", { name: /^Secrets/ }).textContent).toBe("Secrets")
  })

  it("keeps every action reachable in a narrow container: the sub-navigation scrolls instead of hiding screens", async () => {
    // jsdom has no layout, so a 360 px width cannot be measured here: this pins the structure that keeps the
    // actions reachable (a scrolling row of buttons, the main action in the page head), not the pixels.
    serve(readState)
    render(<div style={{ width: 360 }}><Admin onSignedOut={signedOut} /></div>)
    await screen.findByText("OmniRoute du homelab")
    const menu = screen.getByRole("navigation", { name: "Administration" })
    expect(within(menu).getAllByRole("button")).toHaveLength(12)
    expect(menu.querySelector("ul")!.className).toContain("overflow-x-auto")
    // The tabs are no-wrap, so their min-content is wide: without a zero-minimum column (and a nav that may shrink) the
    // one-column grid grew to fit them and pushed the screen past the viewport, clipped on the right (seen at 360 px, 2026-12-21).
    const grid = menu.parentElement!
    expect(grid.className).toContain("grid-cols-[minmax(0,1fr)]")
    expect(menu.className).toContain("min-w-0")
    expect(screen.getByRole("button", { name: /Ajouter un fournisseur/ })).toBeTruthy()
    expect(screen.getByRole("button", { name: "Tester" })).toBeTruthy()
  })
})

describe("Fournisseurs", () => {
  it("shows each connection as a card: name, API, URL, credential, models, last test, switch; and never a key", async () => {
    serve(readState)
    render(<Admin onSignedOut={signedOut} />)
    expect(await screen.findByText("OmniRoute du homelab")).toBeTruthy()
    const card = within(document.querySelector('[data-provider="omniroute"]') as HTMLElement)
    expect(card.getByText("Compatible OpenAI")).toBeTruthy()
    expect(card.getByText("https://omniroute.example/v1")).toBeTruthy()
    expect(card.getByText("Clé enregistrée")).toBeTruthy()
    expect(card.getByText("2 modèles")).toBeTruthy()
    expect(card.getByText("Jamais testé")).toBeTruthy()
    expect(card.getByRole("switch", { name: "Fournisseur OmniRoute du homelab activé" }).getAttribute("aria-checked")).toBe("true")
    // The editor is closed until asked for, and its key input starts empty and is never prefilled from a read.
    expect(providerField("key")).toBeNull()
    editProvider()
    expect(providerField("url").value).toBe("https://omniroute.example/v1")
    expect(providerField("key").value).toBe("")
  })

  it.each([
    ["stored", "Clé enregistrée"],
    ["environment", "Variable d’environnement"],
    ["missing", "Clé manquante"],
  ])("says the credential is %s with the words of the design", async (credential, label) => {
    serve((call) => (call.path === "/api/v1/admin" ? { status: 200, body: { ...STATE, providers: [{ ...STATE.providers[0], credential }] } } : undefined))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    expect(within(document.querySelector('[data-provider="omniroute"]') as HTMLElement).getByText(label)).toBeTruthy()
  })

  it("keeps the advanced settings closed until opened", async () => {
    serve(readState)
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    editProvider()
    const advanced = document.querySelector("[data-section=provider-advanced]") as HTMLDetailsElement
    expect(advanced.open).toBe(false)
    expect(advanced.querySelector("[data-provider-env]")).toBeTruthy()
  })

  it("shows an empty state with the one action to take when there is no connection", async () => {
    serve((call) => (call.path === "/api/v1/admin" ? { status: 200, body: { ...STATE, providers: [], models: [], agents: [], layers: [] } } : undefined))
    render(<Admin onSignedOut={signedOut} />)
    expect(await screen.findByText("Aucun fournisseur")).toBeTruthy()
    expect(screen.getAllByRole("button", { name: /Ajouter un fournisseur/ })).toHaveLength(2)
  })

  it("tests a connection from its card and shows the latency, then an error with its status", async () => {
    let answer: Reply = { status: 200, body: { provider: "omniroute", ok: true, status: 200, models: 2, elapsed_ms: 42 } }
    serve((call) => (call.path === "/api/v1/admin/providers/omniroute/test" ? answer : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    const card = within(document.querySelector('[data-provider="omniroute"]') as HTMLElement)
    fireEvent.click(card.getByRole("button", { name: "Tester" }))
    expect(await card.findByText("OK · 42 ms")).toBeTruthy()
    answer = { status: 200, body: { provider: "omniroute", ok: false, status: 401, error: "Unauthorized", elapsed_ms: 9 } }
    fireEvent.click(card.getByRole("button", { name: "Tester" }))
    expect(await card.findByText("Clé refusée (401). Vérifiez-la, sans espace autour, puis retestez.")).toBeTruthy()
    // A test only reads the announced list: nothing was written.
    expect(catalogueWrites()).toHaveLength(0)
  })

  it("saves the catalogue with the revision it read, keeps what the form does not edit, and toasts the result", async () => {
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue" ? { status: 200, body: { ...STATE, revision: 8 } } : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    // Nothing to save yet: no save bar.
    expect(screen.queryByRole("button", { name: SAVE_CATALOGUE })).toBeNull()
    rename()
    saveCatalogue()
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    const write = catalogueWrites()[0]
    expect(write.body).toMatchObject({ revision: 7 })
    expect(catalogueBody().catalogue.providers.omniroute.base_url).toBe("https://omniroute.example/v1")
    expect(catalogueBody().catalogue.providers.omniroute.label).toBe("Autre nom")
    expect(catalogueBody().catalogue.models).toHaveLength(2)
    // Fields the form does not edit are sent back unchanged: a save never drops them.
    const first = catalogueBody().catalogue.models[0]
    expect(first.variants).toEqual({ high: { reasoning_effort: "high" } })
    expect(first.max_message_tokens).toBe(4000)
    expect(first.supports_parallel_tool_calls).toBe(false)
    expect(first.thinking).toBe("medium")
    expect(first.reasoning_history).toBe("omit")
    expect(write.headers["x-assistant-request"]).toBe("1")
    await waitFor(() => expect(toast().textContent).toMatch(/Enregistré/))
    expect(screen.queryByRole("button", { name: SAVE_CATALOGUE })).toBeNull()
  })

  it("gives up an unsaved edit on request, writing nothing", async () => {
    serve(readState)
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    rename()
    fireEvent.click(screen.getByRole("button", { name: "Annuler les modifications des fournisseurs et des modèles" }))
    expect(providerField("label").value).toBe("OmniRoute du homelab")
    expect(screen.queryByRole("button", { name: SAVE_CATALOGUE })).toBeNull()
    expect(catalogueWrites()).toHaveLength(0)
  })

  it("refuses a write at a moved revision, says so, and refuses every save until the page is reloaded", async () => {
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue"
      ? { status: 409, problem: true, body: { code: "settings_changed", errors: [{ code: "admin", path: "", message: "settings are at revision 9" }] } }
      : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    rename()
    saveCatalogue()
    const banner = await waitFor(() => {
      const found = document.querySelector("[data-section=admin-conflict]") as HTMLElement
      expect(found).toBeTruthy()
      return found
    })
    expect(banner.textContent).toContain("Les réglages ont changé, recharger.")
    expect(toast().textContent).toMatch(/Les réglages ont changé depuis votre lecture/)
    // Saving again is refused on the page: no second request leaves.
    saveCatalogue()
    await waitFor(() => expect(toast().textContent).toMatch(/rechargez d’abord/))
    expect(catalogueWrites()).toHaveLength(1)
    const reads = calls.filter((call) => call.path === "/api/v1/admin").length
    fireEvent.click(within(banner).getByRole("button", { name: /Recharger/ }))
    await waitFor(() => expect(document.querySelector("[data-section=admin-conflict]")).toBeNull())
    expect(calls.filter((call) => call.path === "/api/v1/admin").length).toBeGreaterThan(reads)
    // The page shows what the service now holds: the stale draft is gone.
    expect(providerField("label").value).toBe("OmniRoute du homelab")
  })

  it("writes the engine's problem beside the field it names, and says nothing was written", async () => {
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue"
      ? { status: 422, problem: true, body: { code: "invalid", errors: [{ code: "invalid_base_url", path: "/providers/omniroute/base_url", message: "expected an absolute http or https URL" }] } }
      : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    rename()
    saveCatalogue()
    expect(await screen.findByText(/expected an absolute http or https URL/)).toBeTruthy()
    expect(providerField("url").getAttribute("aria-invalid")).toBe("true")
    expect(toast().textContent).toMatch(/1 champ est signalé à sa place.*Rien n’a été écrit/)
  })

  it("names the field in the message when the engine's problem has no input to sit beside", async () => {
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue"
      ? { status: 422, problem: true, body: { code: "invalid", errors: [{ code: "too_many", path: "/models", message: "at most 512 models" }] } }
      : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    rename()
    saveCatalogue()
    await waitFor(() => expect(toast().textContent).toMatch(/\/models : too_many : at most 512 models/))
  })

  it("stores a key once and says it will never be shown again", async () => {
    serve((call) => (call.path === "/api/v1/admin/providers/omniroute/key" && call.method === "POST"
      ? { status: 200, body: { provider: "omniroute", credential: "stored", replaced: false } }
      : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    editProvider()
    fireEvent.change(providerField("key"), { target: { value: "sk-very-secret" } })
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer la clé/ }))
    await waitFor(() => expect(calls.some((call) => call.path.endsWith("/key"))).toBe(true))
    expect(calls.find((call) => call.path.endsWith("/key"))!.body).toEqual({ api_key: "sk-very-secret" })
    // The field is cleared: a key is never kept in the page after it is sent.
    await waitFor(() => expect(providerField("key").value).toBe(""))
    await waitFor(() => expect(toast().textContent).toMatch(/Clé enregistrée : elle ne sera plus jamais affichée/))
    expect(document.body.textContent).not.toContain("sk-very-secret")
  })

  it("asks for consent, and carries it, when a stored key would move to another address", async () => {
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue" ? { status: 200, body: { ...STATE, revision: 8 } } : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    editProvider()
    fireEvent.change(providerField("url"), { target: { value: "https://elsewhere.example/v1" } })
    expect(await screen.findByText("Une clé utilisable serait envoyée ailleurs")).toBeTruthy()
    fireEvent.click(document.querySelector("[data-confirm-redirect]") as HTMLInputElement)
    saveCatalogue()
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    expect(catalogueBody().confirm_redirect).toBe(true)
  })

  it("asks for consent when a connection keyed by its environment variable names another variable", async () => {
    const environment = { ...STATE, providers: STATE.providers.map((provider) => ({ ...provider, credential: "environment" })) }
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue"
      ? { status: 200, body: { ...environment, revision: 8 } }
      : call.path === "/api/v1/admin" ? { status: 200, body: environment } : undefined))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    editProvider()
    expect(screen.queryByText("Une clé utilisable serait envoyée ailleurs")).toBeNull()
    fireEvent.change(providerField("env"), { target: { value: "OPENAI_API_KEY" } })
    expect(await screen.findByText("Une clé utilisable serait envoyée ailleurs")).toBeTruthy()
    fireEvent.click(document.querySelector("[data-confirm-redirect]") as HTMLInputElement)
    saveCatalogue()
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    expect(catalogueBody().confirm_redirect).toBe(true)
  })

  it("sends no consent when the address of a keyed connection is unchanged", async () => {
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue" ? { status: 200, body: { ...STATE, revision: 8 } } : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    rename()
    expect(screen.queryByText("Une clé utilisable serait envoyée ailleurs")).toBeNull()
    saveCatalogue()
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    expect(catalogueBody().confirm_redirect).toBe(false)
  })

  it("refuses a save that would move a stored key without the consent, and names what to tick", async () => {
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue"
      ? { status: 409, problem: true, body: { code: "redirect_unconfirmed", errors: [{ code: "redirect_unconfirmed", path: "/providers/omniroute/base_url", message: "a key is already stored for omniroute at another address" }] } }
      : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    editProvider()
    fireEvent.change(providerField("url"), { target: { value: "https://elsewhere.example/v1" } })
    saveCatalogue()
    await waitFor(() => expect(toast().textContent).toMatch(/cochez la confirmation avant d’enregistrer/))
  })

  it("shows which extra headers a connection has, and sends none of them back", async () => {
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue" ? { status: 200, body: { ...STATE, revision: 8 } } : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    rename()
    const headers = within(document.querySelector("[data-section=provider-headers]") as HTMLElement)
    expect(headers.getByText("X-Title")).toBeTruthy()
    expect(headers.getByText("valeur conservée")).toBeTruthy()
    saveCatalogue()
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    // Omitted, not emptied: the engine keeps the stored values, which the page never saw.
    expect(catalogueBody().catalogue.providers.omniroute.headers).toBeUndefined()
    expect(catalogueBody().catalogue.providers.omniroute.keep_headers).toEqual(["X-Title"])
  })

  it("disables a connection with a warning that its models stay selected, and sends it disabled", async () => {
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue" ? { status: 200, body: { ...STATE, revision: 8 } } : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    fireEvent.click(screen.getByRole("switch", { name: "Fournisseur OmniRoute du homelab activé" }))
    expect(toast().textContent).toContain("ses 2 modèles restent sélectionnés, leurs appels échoueront")
    expect(within(document.querySelector('[data-provider="omniroute"]') as HTMLElement).getByText("Désactivé")).toBeTruthy()
    saveCatalogue()
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    expect(catalogueBody().catalogue.providers.omniroute.enabled).toBe(false)
  })

  describe("removing a connection", () => {
    it("is refused while a role, persona or workflow names one of its models, and says which", async () => {
      serve((call) => (call.path === "/api/v1/admin" ? { status: 200, body: { ...STATE, models: STATE.models.map((model, at) => ({ ...model, used_by: at === 0 ? ["agents.assistant", "persona coordinator", "workflow classer-factures"] : [] })) } } : undefined))
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      editProvider()
      fireEvent.click(screen.getByRole("button", { name: /Retirer ce fournisseur/ }))
      const blocked = within(document.querySelector("[data-section=provider-in-use]") as HTMLElement)
      expect(blocked.getByText(/ne peut pas être retiré/)).toBeTruthy()
      expect(blocked.getByText(/rôle Assistant \(défaut\), .*coordinator, .*classer-factures/)).toBeTruthy()
      expect(screen.queryByRole("button", { name: /Confirmer le retrait/ })).toBeNull()
      // Nothing was drafted: no save bar.
      expect(screen.queryByRole("button", { name: SAVE_CATALOGUE })).toBeNull()
    })

    it("removes an unused connection with its models only after a confirmation", async () => {
      serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue" ? { status: 200, body: { ...unused, revision: 8 } } : call.path === "/api/v1/admin" ? { status: 200, body: unused } : undefined))
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      editProvider()
      fireEvent.click(screen.getByRole("button", { name: /Retirer ce fournisseur/ }))
      expect(screen.getByText(/et ses 2 modèles/)).toBeTruthy()
      fireEvent.click(screen.getByRole("button", { name: /Annuler le retrait/ }))
      expect(screen.getByText("OmniRoute du homelab")).toBeTruthy()
      fireEvent.click(screen.getByRole("button", { name: /Retirer ce fournisseur/ }))
      fireEvent.click(screen.getByRole("button", { name: /Confirmer le retrait/ }))
      saveCatalogue()
      await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
      expect(catalogueWrites()[0].body).toMatchObject({ catalogue: { providers: {}, models: [] } })
    })
  })

  describe("validation before sending", () => {
    const lastId = () => [...document.querySelectorAll("[data-provider-id]")].at(-1) as HTMLInputElement

    it("refuses a provider without an identifier, at its field, without sending anything", async () => {
      serve(readState)
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      fireEvent.click(screen.getByRole("button", { name: /Ajouter un fournisseur/ }))
      // The presets are not served here: the picker offers the blank form.
      fireEvent.click(await screen.findByRole("button", { name: "Formulaire vide" }))
      saveCatalogue()
      expect(await screen.findByText("Identifiant requis : une connexion sans identifiant ne peut pas être enregistrée.")).toBeTruthy()
      expect(lastId().getAttribute("aria-invalid")).toBe("true")
      expect(catalogueWrites()).toHaveLength(0)
    })

    it("refuses two providers with the same identifier", async () => {
      serve(readState)
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      fireEvent.click(screen.getByRole("button", { name: /Ajouter un fournisseur/ }))
      // The presets are not served here: the picker offers the blank form.
      fireEvent.click(await screen.findByRole("button", { name: "Formulaire vide" }))
      fireEvent.change(lastId(), { target: { value: "omniroute" } })
      saveCatalogue()
      expect((await screen.findAllByText(/Identifiant déjà utilisé par une autre connexion/)).length).toBe(2)
      expect(catalogueWrites()).toHaveLength(0)
    })
  })

  describe("a first import that did not succeed", () => {
    const problem = "models.json : JSON illisible à la ligne 3"

    it("shows the problem and sends the confirmation only once the owner gave it", async () => {
      serve((call) => {
        if (call.method === "POST" && call.path === "/api/v1/admin/catalogue") {
          return (call.body as { confirm_import: boolean }).confirm_import
            ? { status: 200, body: { ...STATE, revision: 8 } }
            : { status: 409, problem: true, body: { code: "import_unconfirmed", errors: [] } }
        }
        return call.path === "/api/v1/admin" ? { status: 200, body: { ...STATE, import_problem: problem } } : undefined
      })
      render(<Admin onSignedOut={signedOut} />)
      expect(await screen.findByText(problem)).toBeTruthy()
      rename()
      saveCatalogue()
      await waitFor(() => expect(toast().textContent).toMatch(/cochez la confirmation de remplacement des fichiers/))
      expect(catalogueWrites()[0].body).toMatchObject({ confirm_import: false })
      fireEvent.click(await screen.findByRole("checkbox", { name: /Je confirme remplacer/ }))
      saveCatalogue()
      await waitFor(() => expect(catalogueWrites()).toHaveLength(2))
      expect(catalogueWrites()[1].body).toMatchObject({ confirm_import: true })
    })

    it("shows no warning when the import went through", async () => {
      serve(readState)
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      expect(screen.queryByRole("checkbox", { name: /Je confirme remplacer/ })).toBeNull()
    })
  })

  describe("selective import of announced models", () => {
    const announced = [
      { id: "combo/deepseek-v4-flash", supports_tools: true, declared: true },
      { id: "combo/alpha", context_window: 64000, max_output_tokens: 8000, supports_tools: true, declared: false },
      { id: "combo/beta", supports_tools: false, declared: false },
      { id: "other/gamma", supports_tools: false, declared: false },
    ]
    const discover = (state: unknown = STATE, models: unknown[] = announced) =>
      serve((call) => {
        if (call.path === "/api/v1/admin/providers/omniroute/test") return { status: 200, body: { provider: "omniroute", ok: true, models: models.length, elapsed_ms: 3 } }
        if (call.path === "/api/v1/admin/providers/omniroute/models") return { status: 200, body: { provider: "omniroute", ok: true, models } }
        if (call.method === "POST" && call.path === "/api/v1/admin/catalogue") return { status: 200, body: { ...STATE, revision: 8 } }
        return call.path === "/api/v1/admin" ? { status: 200, body: state } : undefined
      })
    const open = async () => {
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      editProvider()
      fireEvent.click(screen.getByRole("button", { name: /Tester et lister les modèles/ }))
      await screen.findByRole("checkbox", { name: "combo/alpha" })
    }
    const saved = () => catalogueBody().catalogue.models

    it("lists what the connection announces, marks what is declared, and adds only what the owner ticked", async () => {
      discover()
      await open()
      // The same probe fills the card's last test.
      expect(within(document.querySelector('[data-provider="omniroute"]') as HTMLElement).getByText("OK · 3 ms")).toBeTruthy()
      // A model that is already declared is shown as declared and cannot be selected again.
      expect((screen.getByRole("checkbox", { name: "combo/deepseek-v4-flash" }) as HTMLInputElement).disabled).toBe(true)
      fireEvent.click(screen.getByRole("checkbox", { name: "combo/alpha" }))
      expect(screen.getByText(/1 modèle sélectionné/)).toBeTruthy()
      fireEvent.click(screen.getByRole("button", { name: /Ajouter la sélection/ }))
      await waitFor(() => expect(toast().textContent).toMatch(/1 modèle\(s\) ajouté\(s\) au brouillon/))
      saveCatalogue()
      await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
      expect(saved().map((model) => model.model)).toEqual(["combo/deepseek-v4-flash", "openrouter/typesafe/jev-1.14", "combo/alpha"])
      expect(saved()[2]).toMatchObject({ provider: "omniroute", api: "chat", context_window: 64000, max_output_tokens: 8000, supports_tools: true, enabled: true })
    })

    it("filters the announced list and selects only the visible entries", async () => {
      discover()
      await open()
      fireEvent.change(screen.getByLabelText("Filtrer les modèles annoncés"), { target: { value: "combo/" } })
      expect(screen.queryByRole("checkbox", { name: "other/gamma" })).toBeNull()
      fireEvent.click(screen.getByRole("button", { name: /Sélectionner les modèles visibles/ }))
      expect(screen.getByText(/2 modèles sélectionnés/)).toBeTruthy()
      fireEvent.click(screen.getByRole("button", { name: /Tout désélectionner/ }))
      expect(screen.getByText(/Aucun modèle sélectionné/)).toBeTruthy()
    })

    it("lists more than the first 24 announced models", async () => {
      const many = Array.from({ length: 60 }, (_, at) => ({ id: `bulk/m${at}`, supports_tools: false, declared: false }))
      discover(STATE, [{ id: "combo/alpha", supports_tools: true, declared: false }, ...many])
      await open()
      expect(screen.getByRole("checkbox", { name: "bulk/m59" })).toBeTruthy()
    })

    it("refuses an import that would pass the 512 models the engine accepts, and changes nothing", async () => {
      const bulk = Array.from({ length: 510 }, (_, at) => ({ ...STATE.models[0], alias: `omniroute/bulk/${at}`, model: `bulk/${at}`, used_by: [] }))
      discover({ ...STATE, models: [STATE.models[0], ...bulk] })
      await open()
      fireEvent.click(screen.getByRole("button", { name: /Sélectionner les modèles visibles/ }))
      fireEvent.click(screen.getByRole("button", { name: /Ajouter la sélection/ }))
      await waitFor(() => expect(toast().textContent).toMatch(/dépasserait la limite de 512 modèles/))
      // The draft did not move: there is nothing to save.
      expect(screen.queryByRole("button", { name: SAVE_CATALOGUE })).toBeNull()
      expect(catalogueWrites()).toHaveLength(0)
    })
  })
})

describe("Modèles", () => {
  const row = (alias: string) => document.querySelector(`[data-model="${alias}"]`) as HTMLElement
  const select = (alias: string) => fireEvent.click(within(row(alias)).getByRole("button", { name: /./ }))
  const JEV = "omniroute/openrouter/typesafe/jev-1.14"
  const FLASH = "omniroute/combo/deepseek-v4-flash"

  it("lists each model with its identifier, connection, kind, variant, who uses it and its switch", async () => {
    serve(readState)
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Modèles")
    const flash = within(row(FLASH))
    expect(flash.getByText("combo/deepseek-v4-flash")).toBeTruthy()
    expect(flash.getByText("OmniRoute du homelab · Chat · high")).toBeTruthy()
    expect(flash.getByText("rôle Assistant (défaut)")).toBeTruthy()
    expect(within(row(JEV)).getByText("OmniRoute du homelab · Décision")).toBeTruthy()
    expect(flash.getByRole("switch", { name: `Modèle ${FLASH} activé` }).getAttribute("aria-checked")).toBe("true")
  })

  it("shows an empty state that points at the connections when there is none, and offers to declare when there is one", async () => {
    serve((call) => (call.path === "/api/v1/admin" ? { status: 200, body: { ...STATE, providers: [], models: [], agents: [], layers: [] } } : undefined))
    const first = render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("Aucun fournisseur")
    nav("Modèles")
    const empty = within(document.querySelector("[data-section=models-empty]") as HTMLElement)
    expect(empty.getByText("Aucun modèle")).toBeTruthy()
    fireEvent.click(empty.getByRole("button", { name: "Ajouter un fournisseur" }))
    expect(screen.getByRole("heading", { level: 1, name: "Fournisseurs" })).toBeTruthy()
    first.unmount()
    serve((call) => (call.path === "/api/v1/admin" ? { status: 200, body: { ...STATE, models: [], agents: [], layers: [] } } : undefined))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Modèles")
    expect(within(document.querySelector("[data-section=models-empty]") as HTMLElement).getByRole("button", { name: /Déclarer un modèle/ })).toBeTruthy()
  })

  it("opens a detail with the alias, the API kind, the variant, the capabilities and who uses the model, with links", async () => {
    serve((call) => (call.path === "/api/v1/admin"
      ? { status: 200, body: { ...STATE, models: [{ ...STATE.models[0], used_by: ["agents.assistant", "persona coordinator", "workflow classer-factures"] }, STATE.models[1]] } }
      : undefined))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Modèles")
    select(FLASH)
    const detail = within(screen.getByRole("complementary", { name: "Détail de combo/deepseek-v4-flash" }))
    expect(detail.getByText(FLASH)).toBeTruthy()
    expect((detail.getByLabelText("Variante par défaut") as HTMLSelectElement).value).toBe("high")
    expect((detail.getByLabelText("Contexte") as HTMLInputElement).value).toBe("1000000")
    expect((detail.getByLabelText("Sortie max") as HTMLInputElement).value).toBe("128000")
    expect(detail.getByRole("radio", { name: "Chat" }).getAttribute("aria-checked") ?? detail.getByRole("radio", { name: "Chat" }).getAttribute("data-checked")).not.toBeNull()
    const users = within(document.querySelector("[data-section=model-used-by]") as HTMLElement)
    expect(users.getByRole("link", { name: "coordinator" }).getAttribute("href")).toBe("#personas/coordinator")
    expect(users.getByRole("link", { name: "classer-factures" }).getAttribute("href")).toBe("#workflows/classer-factures")
    fireEvent.click(users.getByRole("button", { name: "rôle Assistant (défaut)" }))
    expect(screen.getByRole("heading", { level: 1, name: "Rôles" })).toBeTruthy()
  })

  it("refuses to disable a model a role still names, says who, and changes nothing", async () => {
    serve(readState)
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Modèles")
    fireEvent.click(within(row(FLASH)).getByRole("switch", { name: `Modèle ${FLASH} activé` }))
    expect(toast().textContent).toContain(`${FLASH} est utilisé par rôle Assistant (défaut) : réattribuez ces usages avant de le désactiver.`)
    expect(within(row(FLASH)).getByRole("switch", { name: `Modèle ${FLASH} activé` }).getAttribute("aria-checked")).toBe("true")
    expect(screen.queryByRole("button", { name: SAVE_CATALOGUE })).toBeNull()
  })

  it("refuses to remove a model a role still names, and disables an unused one in the draft", async () => {
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue" ? { status: 200, body: { ...STATE, revision: 8 } } : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Modèles")
    select(FLASH)
    expect((screen.getByRole("button", { name: `Retirer ${FLASH}` }) as HTMLButtonElement).disabled).toBe(true)
    expect(screen.getByText(/Réattribuez ces usages dans Rôles/)).toBeTruthy()
  })

  it("disables a model nobody names and sends it disabled", async () => {
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue" ? { status: 200, body: { ...unused, revision: 8 } } : call.path === "/api/v1/admin" ? { status: 200, body: unused } : undefined))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Modèles")
    fireEvent.click(within(row(FLASH)).getByRole("switch", { name: `Modèle ${FLASH} activé` }))
    saveCatalogue()
    await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
    expect(catalogueBody().catalogue.models[0].enabled).toBe(false)
  })

  it("refuses to change the API kind of a model a role uses as another kind", async () => {
    serve(readState)
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Modèles")
    select(JEV)
    fireEvent.click(screen.getByRole("radio", { name: "Chat" }))
    expect(toast().textContent).toContain("Utilisé comme Décision par couche Décision : changez d’abord ces rôles.")
    expect(screen.queryByRole("button", { name: SAVE_CATALOGUE })).toBeNull()
  })

  it("reads the dependencies of the model the owner opens, by its alias", async () => {
    serve((call) => (call.path.startsWith("/api/v1/admin/models/usage")
      ? { status: 200, body: { alias: JEV, roles: ["layers.instinct"], personas: [], workflows: ["tri"], conversations: 2 } }
      : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Modèles")
    select(JEV)
    fireEvent.click(screen.getByRole("button", { name: /Lire les dépendances/ }))
    await waitFor(() => expect(calls.some((call) => call.path.startsWith("/api/v1/admin/models/usage"))).toBe(true))
    expect(calls.find((call) => call.path.startsWith("/api/v1/admin/models/usage"))!.path).toContain(encodeURIComponent(JEV))
    expect(await screen.findByText("tri")).toBeTruthy()
    expect(screen.getByText("2")).toBeTruthy()
  })

  it("filters by connection when sent from a connection card", async () => {
    const second = { ...STATE.providers[0], id: "mistral", label: "Mistral", models: 1 }
    const model = { ...STATE.models[0], alias: "mistral/large", provider: "mistral", model: "large", used_by: [] }
    serve((call) => (call.path === "/api/v1/admin" ? { status: 200, body: { ...STATE, providers: [STATE.providers[0], second], models: [...STATE.models, model] } } : undefined))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("Mistral")
    fireEvent.click(within(document.querySelector('[data-provider="mistral"]') as HTMLElement).getByRole("button", { name: "Modèles" }))
    expect(row("mistral/large")).toBeTruthy()
    expect(row(FLASH)).toBeNull()
  })

  it("refuses a model declared twice under the same alias, and a model without an identifier", async () => {
    serve(readState)
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Modèles")
    fireEvent.click(screen.getByRole("button", { name: /Déclarer un modèle/ }))
    saveCatalogue()
    expect(await screen.findByText("Identifiant distant requis.")).toBeTruthy()
    fireEvent.change(document.querySelector("[data-model-id]") as HTMLInputElement, { target: { value: "combo/deepseek-v4-flash" } })
    saveCatalogue()
    expect((await screen.findAllByText(/Alias déjà déclaré/)).length).toBe(2)
    expect(catalogueWrites()).toHaveLength(0)
  })
})

describe("Rôles", () => {
  const documentOf = () => (assignmentWrites()[0].body as { assignments: Record<string, any> }).assignments
  const open = async (state: unknown = STATE) => {
    serve((call) => (call.path === "/api/v1/admin/assignments" ? { status: 200, body: { ...STATE, revision: 8 } } : call.path === "/api/v1/admin" ? { status: 200, body: state } : undefined))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Rôles")
  }
  const saveRoles = () => fireEvent.click(screen.getByRole("button", { name: "Enregistrer les rôles" }))

  it("groups the choices as the design does and names the decision layer as a decision, never a conversation model", async () => {
    await open()
    for (const group of ["Conversation", "Décision", "Code", "Arrière-plan"]) expect(screen.getByRole("heading", { level: 2, name: group })).toBeTruthy()
    expect(screen.getByText(/n’est jamais un modèle de conversation/)).toBeTruthy()
    expect(screen.getByText("Assistant (défaut)")).toBeTruthy()
    // The layer offers only enabled catalogue aliases that speak its API (systemone for Décision),
    // so it never names something absent or a model the engine would refuse.
    const layer = screen.getByLabelText("Modèle de la couche Décision") as HTMLSelectElement
    expect([...layer.options].map((option) => option.value)).toEqual([JEV_ALIAS])
  })

  it("says why a model is missing from the decision choices and leads to where its type is set", async () => {
    await open()
    const help = document.querySelector("[data-section=admin-decision-help]") as HTMLElement
    expect(help.textContent).toContain("Seuls les modèles activés dont le type d’API est « Décision » sont proposés ici.")
    fireEvent.click(within(help).getByRole("button", { name: "Choisir le type d’un modèle" }))
    expect(screen.getByRole("heading", { level: 1, name: "Modèles" })).toBeTruthy()
  })

  it("saves the roles with the revision read and says the next conversations use them", async () => {
    await open()
    expect(screen.queryByRole("button", { name: "Enregistrer les rôles" })).toBeNull()
    fireEvent.change(screen.getByLabelText("Rôle par défaut"), { target: { value: "coordinator" } })
    saveRoles()
    await waitFor(() => expect(assignmentWrites()).toHaveLength(1))
    expect(assignmentWrites()[0].body).toMatchObject({ revision: 7 })
    expect(documentOf().default_agent).toBe("coordinator")
    expect(documentOf().layers.instinct.model).toBe(JEV_ALIAS)
    await waitFor(() => expect(toast().textContent).toMatch(/Rôles enregistrés/))
  })

  it("adds a layer that is not yet present and removes one back to inheritance", async () => {
    await open()
    // No enabled fim model: the completion layer cannot be added on a model that would be refused.
    expect((screen.getByRole("button", { name: /Réflexe/ }) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.click(screen.getByRole("button", { name: /Réflexion d’arrière-plan/ }))
    fireEvent.click(screen.getByRole("button", { name: "Retirer la couche Décision" }))
    saveRoles()
    await waitFor(() => expect(assignmentWrites()).toHaveLength(1))
    expect(Object.keys(documentOf().layers)).toEqual(["metacognition"])
    expect(documentOf().layers.metacognition.model).toBe("omniroute/combo/deepseek-v4-flash")
    expect(documentOf().agents.assistant).toMatchObject({ model: "omniroute/combo/deepseek-v4-flash", variant: "high" })
  })

  it("adds an agent role with a model and an optional variant, and removes one", async () => {
    await open({ ...STATE, agents: [...STATE.agents, { role: "coordinator", model: "omniroute/combo/deepseek-v4-flash" }] })
    fireEvent.click(screen.getByRole("button", { name: "Retirer le rôle Coordinateur" }))
    fireEvent.change(screen.getByLabelText("Nom du nouveau rôle"), { target: { value: "researcher" } })
    fireEvent.change(screen.getByLabelText("Variante du nouveau rôle (facultatif)"), { target: { value: "high" } })
    fireEvent.click(screen.getByRole("button", { name: /Ajouter le rôle/ }))
    saveRoles()
    await waitFor(() => expect(assignmentWrites()).toHaveLength(1))
    expect(documentOf().agents).toEqual({
      assistant: { model: "omniroute/combo/deepseek-v4-flash", variant: "high" },
      researcher: { model: "omniroute/combo/deepseek-v4-flash", variant: "high" },
    })
  })

  it("refuses a role that already exists, next to the field, and states the real priority order", async () => {
    await open()
    fireEvent.change(screen.getByLabelText("Nom du nouveau rôle"), { target: { value: "assistant" } })
    fireEvent.click(screen.getByRole("button", { name: /Ajouter le rôle/ }))
    expect(await screen.findByText(/Le rôle assistant existe déjà/)).toBeTruthy()
    expect(screen.getByText(/l’affectation du rôle, puis le modèle que nomme la définition du persona, puis le rôle par défaut/)).toBeTruthy()
    expect(screen.queryByRole("button", { name: "Enregistrer les rôles" })).toBeNull()
  })

  it("names the built-in workflow decision model next to the empty choice, and omits it when none is chosen", async () => {
    await open({ ...STATE, workflow_decision: null, workflow_decision_default: "systemone/built-in" })
    const field = screen.getByLabelText("Modèle de décision des workflows") as HTMLSelectElement
    expect([...field.options].map((option) => option.value)).toEqual(["", JEV_ALIAS])
    expect(field.options[0].textContent).toBe("Par défaut (systemone/built-in, indisponible)")
    expect(screen.getByText(/versions approuvées gardent le leur/)).toBeTruthy()
    fireEvent.change(screen.getByLabelText("Rôle par défaut"), { target: { value: "coordinator" } })
    saveRoles()
    await waitFor(() => expect(assignmentWrites()).toHaveLength(1))
    expect("workflow_decision" in documentOf()).toBe(false)
  })

  it("names an available built-in decision model plainly", async () => {
    await open({ ...STATE, workflow_decision: null, workflow_decision_default: JEV_ALIAS })
    expect((screen.getByLabelText("Modèle de décision des workflows") as HTMLSelectElement).options[0].textContent).toBe(`Par défaut (${JEV_ALIAS})`)
    expect(document.querySelector("[data-workflow-decision-default]")!.textContent).toBe(`Défaut intégré : ${JEV_ALIAS}`)
  })

  it("sends the workflow decision model the owner chose, and shows the stored one", async () => {
    await open({ ...STATE, workflow_decision: JEV_ALIAS, workflow_decision_default: "systemone/built-in" })
    const field = screen.getByLabelText("Modèle de décision des workflows") as HTMLSelectElement
    expect(field.value).toBe(JEV_ALIAS)
    fireEvent.change(screen.getByLabelText("Rôle par défaut"), { target: { value: "coordinator" } })
    saveRoles()
    await waitFor(() => expect(assignmentWrites()).toHaveLength(1))
    expect(documentOf().workflow_decision).toBe(JEV_ALIAS)
  })

  it("flags a role whose model is switched off or gone, without proposing a replacement", async () => {
    await open({ ...STATE, models: STATE.models.map((model, at) => (at === 0 ? { ...model, enabled: false } : model)) })
    const row = within(document.querySelector('[data-agent="assistant"]') as HTMLElement)
    expect(row.getByText("Modèle désactivé")).toBeTruthy()
    expect(row.getByText(/\(indisponible\)/)).toBeTruthy()
    expect(screen.queryByText(/Remplacer/)).toBeNull()
  })

  it("keeps an unsaved role edit until it is saved or given up", async () => {
    await open()
    fireEvent.change(screen.getByLabelText("Rôle par défaut"), { target: { value: "coordinator" } })
    fireEvent.click(screen.getByRole("button", { name: "Annuler les modifications des rôles" }))
    expect((screen.getByLabelText("Rôle par défaut") as HTMLInputElement).value).toBe("assistant")
    expect(assignmentWrites()).toHaveLength(0)
  })
})

const JEV_ALIAS = "omniroute/openrouter/typesafe/jev-1.14"

describe("independent drafts", () => {
  it("keeps an unsaved catalogue edit when the roles are saved", async () => {
    serve((call) => (call.path === "/api/v1/admin/assignments" ? { status: 200, body: { ...STATE, revision: 8 } } : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    rename()
    nav("Rôles")
    fireEvent.change(screen.getByLabelText("Rôle par défaut"), { target: { value: "coordinator" } })
    fireEvent.click(screen.getByRole("button", { name: "Enregistrer les rôles" }))
    await waitFor(() => expect(toast().textContent).toMatch(/Rôles enregistrés/))
    nav("Fournisseurs")
    expect(providerField("label").value).toBe("Autre nom")
    expect(screen.getByRole("button", { name: SAVE_CATALOGUE })).toBeTruthy()
  })

  it("keeps an unsaved role edit when the catalogue is saved", async () => {
    serve((call) => (call.path === "/api/v1/admin/catalogue" && call.method === "POST" ? { status: 200, body: { ...STATE, revision: 8 } } : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Rôles")
    fireEvent.change(screen.getByLabelText("Rôle par défaut"), { target: { value: "coordinator" } })
    nav("Fournisseurs")
    rename()
    saveCatalogue()
    await waitFor(() => expect(toast().textContent).toMatch(/Enregistré :/))
    nav("Rôles")
    expect((screen.getByLabelText("Rôle par défaut") as HTMLInputElement).value).toBe("coordinator")
  })

  it("keeps an unsaved role edit when a catalogue save loses its revision and the page is reloaded", async () => {
    serve((call) => (call.path === "/api/v1/admin/catalogue" && call.method === "POST"
      ? { status: 409, problem: true, body: { code: "settings_changed", errors: [{ code: "admin", path: "", message: "settings are at revision 9" }] } }
      : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Rôles")
    fireEvent.change(screen.getByLabelText("Rôle par défaut"), { target: { value: "coordinator" } })
    nav("Fournisseurs")
    rename()
    saveCatalogue()
    const banner = await waitFor(() => {
      const found = document.querySelector("[data-section=admin-conflict]") as HTMLElement
      expect(found).toBeTruthy()
      return found
    })
    fireEvent.click(within(banner).getByRole("button", { name: /Recharger/ }))
    await waitFor(() => expect(document.querySelector("[data-section=admin-conflict]")).toBeNull())
    expect(providerField("label").value).toBe("OmniRoute du homelab")
    nav("Rôles")
    expect((screen.getByLabelText("Rôle par défaut") as HTMLInputElement).value).toBe("coordinator")
  })

  it("keeps both drafts when a key is stored", async () => {
    serve((call) => (call.path === "/api/v1/admin/providers/omniroute/key" ? { status: 200, body: { provider: "omniroute", credential: "stored", replaced: true } } : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    rename()
    nav("Rôles")
    fireEvent.change(screen.getByLabelText("Rôle par défaut"), { target: { value: "coordinator" } })
    nav("Fournisseurs")
    fireEvent.change(providerField("key"), { target: { value: "sk-new" } })
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer la clé/ }))
    await waitFor(() => expect(toast().textContent).toMatch(/Clé remplacée/))
    expect(providerField("label").value).toBe("Autre nom")
    nav("Rôles")
    expect((screen.getByLabelText("Rôle par défaut") as HTMLInputElement).value).toBe("coordinator")
  })
})

describe("Secrets", () => {
  const SECRET = "sk-secret-never-in-the-dom-0009"
  const NAME = "mailbox_password"
  const secretsRoute = (items: Array<{ name: string; set_at: string }>, state = "unlocked") => (call: Call): Reply | undefined =>
    call.path === "/api/v1/admin/secrets" && call.method === "GET" ? { status: 200, body: { items, state } } : readState(call)

  it("lists, stores, replaces and deletes secrets, and never shows a value again", async () => {
    let items = [{ name: NAME, set_at: "2026-12-20T09:00:00Z" }]
    serve((call) => {
      if (call.path === "/api/v1/admin/secrets/gateway_token" && call.method === "PUT") {
        items = [...items, { name: "gateway_token", set_at: "2026-12-20T10:00:00Z" }]
        return { status: 204 }
      }
      if (call.path === `/api/v1/admin/secrets/${NAME}` && call.method === "PUT") return { status: 204 }
      if (call.path === `/api/v1/admin/secrets/${NAME}` && call.method === "DELETE") {
        items = items.filter((item) => item.name !== NAME)
        return { status: 204 }
      }
      return secretsRoute(items)(call)
    })
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Secrets")
    expect(await screen.findByText(NAME)).toBeTruthy()
    expect(screen.getByText("Coffre déverrouillé.")).toBeTruthy()
    expect((document.querySelector("[data-action=store-secret]") as HTMLButtonElement).disabled).toBe(false)
    expect(screen.getByText(/défini le/)).toBeTruthy()
    expect(screen.getByText(/Ne collez jamais un secret dans la conversation/)).toBeTruthy()
    const name = document.querySelector("[data-secret-name]") as HTMLInputElement
    const value = document.querySelector("[data-secret-value]") as HTMLInputElement
    expect(value.type).toBe("password")
    fireEvent.change(name, { target: { value: "gateway_token" } })
    fireEvent.change(value, { target: { value: SECRET } })
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer le secret/ }))
    await waitFor(() => expect(calls.some((call) => call.method === "PUT" && call.path === "/api/v1/admin/secrets/gateway_token")).toBe(true))
    const write = calls.find((call) => call.method === "PUT" && call.path === "/api/v1/admin/secrets/gateway_token")!
    expect(write.body).toEqual({ value: SECRET })
    expect(write.headers["x-assistant-request"]).toBe("1")
    await waitFor(() => expect((document.querySelector("[data-secret-value]") as HTMLInputElement).value).toBe(""))
    expect(await screen.findByText("gateway_token")).toBeTruthy()
    expect(document.body.textContent).not.toContain(SECRET)
    // Replace: the name is filled in, the value stays empty, and the old value is never needed.
    fireEvent.click(screen.getByRole("button", { name: `Remplacer le secret ${NAME}` }))
    expect((document.querySelector("[data-secret-name]") as HTMLInputElement).value).toBe(NAME)
    expect((document.querySelector("[data-secret-value]") as HTMLInputElement).value).toBe("")
    fireEvent.click(screen.getByRole("button", { name: `Supprimer le secret ${NAME}` }))
    fireEvent.click(await screen.findByRole("button", { name: /Confirmer la suppression/ }))
    await waitFor(() => expect(calls.some((call) => call.method === "DELETE" && call.path === `/api/v1/admin/secrets/${NAME}`)).toBe(true))
    await waitFor(() => expect(screen.queryByText(NAME)).toBeNull())
  })

  it("says what uses a secret before deleting it, and what a new value could not change", async () => {
    let items = [{ name: NAME, set_at: "2026-12-20T09:00:00Z" }]
    serve((call) => {
      if (call.path === `/api/v1/admin/secrets/${NAME}` && call.method === "DELETE") return {
        status: 409, problem: true,
        body: { code: "secret_in_use", errors: [{ code: "server", path: "", message: "boite" }, { code: "telegram", path: "", message: "Telegram" }] },
      }
      if (call.path === `/api/v1/admin/secrets/${NAME}?confirm=true`) {
        items = []
        return { status: 204 }
      }
      if (call.path === `/api/v1/admin/secrets/${NAME}` && call.method === "PUT") return {
        status: 200, body: { not_in_service: [{ persona: "budget", server: "boite", why: "401 Unauthorized", kept_former: true }] },
      }
      return secretsRoute(items)(call)
    })
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Secrets")
    await screen.findByText(NAME)
    fireEvent.change(document.querySelector("[data-secret-name]")!, { target: { value: NAME } })
    fireEvent.change(document.querySelector("[data-secret-value]")!, { target: { value: SECRET } })
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer le secret/ }))
    expect(await screen.findByText(/boite \(401 Unauthorized\).*ancienne connexion reste en service/)).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: `Supprimer le secret ${NAME}` }))
    fireEvent.click(await screen.findByRole("button", { name: /Confirmer la suppression/ }))
    expect(await screen.findByText(/serveur MCP boite, Telegram/)).toBeTruthy()
    expect(screen.getByText(NAME)).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: /Supprimer quand même/ }))
    await waitFor(() => expect(screen.queryByText(NAME)).toBeNull())
  })

  it("says when what names a secret could not be read", async () => {
    serve((call) => call.method === "DELETE" ? { status: 409, problem: true, body: { code: "secret_in_use", errors: [{ code: "unreadable", path: "", message: "persona-mcp.json" }] } }
      : secretsRoute([{ name: NAME, set_at: "2026-12-20T09:00:00Z" }])(call))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Secrets")
    await screen.findByText(NAME)
    fireEvent.click(screen.getByRole("button", { name: `Supprimer le secret ${NAME}` }))
    fireEvent.click(await screen.findByRole("button", { name: /Confirmer la suppression/ }))
    expect(await screen.findByText(/Impossible de vérifier ce qui le nomme : persona-mcp\.json/)).toBeTruthy()
    expect(screen.getByRole("button", { name: /Supprimer quand même/ })).toBeTruthy()
  })

  it("sends the owner to Réglages for the bot token of Telegram", async () => {
    serve(secretsRoute([]))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Secrets")
    expect(await screen.findByText(/Le jeton du bot Telegram se saisit dans l’écran Réglages/)).toBeTruthy()
  })

  it("shows an empty state when no secret is stored", async () => {
    serve(secretsRoute([]))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Secrets")
    expect(await screen.findByText("Aucun secret enregistré")).toBeTruthy()
  })

  it("names a read that failed, with a retry", async () => {
    let attempts = 0
    serve((call) => {
      if (call.path === "/api/v1/admin/secrets") {
        attempts += 1
        return attempts === 1 ? { status: 500, problem: true, body: { code: "vault_unreadable" } } : { status: 200, body: { items: [], state: "unlocked" } }
      }
      return readState(call)
    })
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Secrets")
    expect(await screen.findByText("Impossible de lire les secrets")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: /Réessayer/ }))
    expect(await screen.findByText("Coffre déverrouillé.")).toBeTruthy()
  })

  it.each([
    ["locked:key_missing", "Coffre verrouillé : clé absente."],
    ["locked:key_wrong", "Coffre verrouillé : clé incorrecte."],
  ])("shows the locked vault state %s and disables edits", async (state, label) => {
    serve(secretsRoute([{ name: NAME, set_at: "2026-12-20T09:00:00Z" }], state))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Secrets")
    expect(await screen.findByText(label)).toBeTruthy()
    expect(screen.getByText(NAME)).toBeTruthy()
    expect(document.querySelector("[data-vault-state]")?.getAttribute("data-vault-state")).toBe(state)
    expect((document.querySelector("[data-secret-name]") as HTMLInputElement).disabled).toBe(true)
    expect((document.querySelector("[data-secret-value]") as HTMLInputElement).disabled).toBe(true)
    expect((document.querySelector("[data-action=store-secret]") as HTMLButtonElement).disabled).toBe(true)
    expect((document.querySelector("[data-action=delete-secret]") as HTMLButtonElement).disabled).toBe(true)
    expect((document.querySelector("[data-action=replace-secret]") as HTMLButtonElement).disabled).toBe(true)
  })
})

describe("Réglages", () => {
  const SETTINGS = {
    revision: "sha256:settings-one",
    telegram: { quiet_start: "22:00", quiet_end: "08:00", notify_enabled: false, max_per_hour: 6, web_url: null, digest_at: "08:00" },
    auto_tasks: { per_persona: 1, total: 4, per_hour: 6 },
    applies: "now",
  }
  const settingsWrites = () => calls.filter((call) => call.method === "PUT" && call.path === "/api/v1/admin/settings")
  const setting = (key: string) => document.querySelector(`[data-setting="${key}"]`) as HTMLInputElement
  const open = async (route: (call: Call) => Reply | undefined) => {
    serve((call) => (call.path === "/api/v1/admin/settings" && call.method === "GET" ? { status: 200, body: SETTINGS } : route(call) ?? readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Réglages")
    await waitFor(() => expect(setting("quiet_start")).toBeTruthy())
  }

  it("saves the settings with their revision and says they apply at once", async () => {
    await open((call) => {
      if (call.path !== "/api/v1/admin/settings" || call.method !== "PUT") return undefined
      const body = call.body as { telegram: unknown; auto_tasks: unknown }
      return { status: 200, body: { ...SETTINGS, revision: "sha256:settings-two", telegram: body.telegram, auto_tasks: body.auto_tasks, applies: "now" } }
    })
    expect(setting("quiet_start").value).toBe("22:00")
    expect(screen.queryByRole("button", { name: /Enregistrer les réglages/ })).toBeNull()
    fireEvent.change(setting("quiet_start"), { target: { value: "21:30" } })
    fireEvent.change(setting("quiet_end"), { target: { value: "07:15" } })
    fireEvent.click(setting("notify_enabled"))
    fireEvent.change(setting("max_per_hour"), { target: { value: "12" } })
    fireEvent.change(setting("web_url"), { target: { value: "https://bosco.example/" } })
    fireEvent.click(setting("digest_off"))
    fireEvent.change(setting("auto_total"), { target: { value: "8" } })
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer les réglages/ }))
    await waitFor(() => expect(settingsWrites()).toHaveLength(1))
    const write = settingsWrites()[0]
    expect(write.headers["x-assistant-request"]).toBe("1")
    expect(write.body).toMatchObject({
      revision: "sha256:settings-one",
      telegram: { quiet_start: "21:30", quiet_end: "07:15", notify_enabled: true, max_per_hour: 12, web_url: "https://bosco.example/", digest_at: null },
      auto_tasks: { per_persona: 1, total: 8, per_hour: 6 },
    })
    await waitFor(() => expect(document.querySelector("[data-applies=now]")?.textContent).toBe("Appliqué immédiatement."))
    await waitFor(() => expect(toast().textContent).toMatch(/Réglages enregistrés/))
  })

  it("says Telegram is not configured and still saves the automatic-task bounds", async () => {
    serve((call) => {
      if (call.path === "/api/v1/admin/settings" && call.method === "GET") return { status: 200, body: { ...SETTINGS, telegram: null } }
      if (call.path === "/api/v1/admin/settings" && call.method === "PUT") {
        return { status: 200, body: { ...SETTINGS, telegram: null, revision: "sha256:settings-two", auto_tasks: (call.body as { auto_tasks: unknown }).auto_tasks } }
      }
      return readState(call)
    })
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Réglages")
    expect(await screen.findByText(/Telegram n’est pas configuré/)).toBeTruthy()
    expect(setting("quiet_start")).toBeNull()
    fireEvent.change(setting("auto_per_persona"), { target: { value: "3" } })
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer les réglages/ }))
    await waitFor(() => expect(settingsWrites()).toHaveLength(1))
    expect(settingsWrites()[0].body).toMatchObject({ telegram: null, auto_tasks: { per_persona: 3, total: 4, per_hour: 6 } })
  })

  it("writes a refused field beside its input and keeps the draft", async () => {
    await open((call) => (call.path === "/api/v1/admin/settings" && call.method === "PUT"
      ? { status: 422, problem: true, body: { code: "invalid", errors: [{ code: "invalid_time", path: "/telegram/quiet_start", message: "expected HH:MM" }] } }
      : undefined))
    fireEvent.change(setting("quiet_start"), { target: { value: "25:99" } })
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer les réglages/ }))
    expect(await screen.findByText(/expected HH:MM/)).toBeTruthy()
    expect(setting("quiet_start").getAttribute("aria-invalid")).toBe("true")
    expect(setting("quiet_start").value).toBe("25:99")
  })

  it("says the settings changed, refuses to save until reloaded, and reloads on request", async () => {
    await open((call) => (call.path === "/api/v1/admin/settings" && call.method === "PUT"
      ? { status: 409, problem: true, body: { code: "settings_changed", errors: [] } }
      : undefined))
    fireEvent.change(setting("auto_total"), { target: { value: "9" } })
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer les réglages/ }))
    const banner = await waitFor(() => {
      const found = document.querySelector("[data-section=settings-conflict]") as HTMLElement
      expect(found).toBeTruthy()
      return found
    })
    expect(banner.textContent).toContain("Les réglages ont changé, recharger.")
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer les réglages/ }))
    expect(settingsWrites()).toHaveLength(1)
    fireEvent.click(within(banner).getByRole("button", { name: /Recharger/ }))
    await waitFor(() => expect(document.querySelector("[data-section=settings-conflict]")).toBeNull())
    expect(setting("auto_total").value).toBe("4")
  })

  it("names a read that failed, with a retry", async () => {
    let attempts = 0
    serve((call) => {
      if (call.path === "/api/v1/admin/settings" && call.method === "GET") {
        attempts += 1
        return attempts === 1 ? { status: 500, problem: true, body: { code: "settings_unreadable" } } : { status: 200, body: SETTINGS }
      }
      return readState(call)
    })
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    nav("Réglages")
    const failed = (await screen.findByText("Impossible de lire les réglages")).closest("[data-section=admin-read-error]") as HTMLElement
    fireEvent.click(within(failed).getByRole("button", { name: /Réessayer/ }))
    await waitFor(() => expect(setting("quiet_start")).toBeTruthy())
  })
})
