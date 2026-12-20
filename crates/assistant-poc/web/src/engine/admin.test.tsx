// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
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
  cleanup()
  vi.unstubAllGlobals()
  signedOut.mockReset()
})

describe("the administration screen", () => {
  it("lists the connections with where their credential comes from, and never a key", async () => {
    serve(readState)
    render(<Admin onSignedOut={signedOut} />)
    expect(await screen.findByText("OmniRoute du homelab")).toBeTruthy()
    expect(screen.getByText("clé enregistrée")).toBeTruthy()
    const url = document.querySelector("[data-provider-url]") as HTMLInputElement
    expect(url.value).toBe("https://omniroute.example/v1")
    // The key input starts empty and is never prefilled from a read.
    const key = document.querySelector("[data-provider-key]") as HTMLInputElement
    expect(key.value).toBe("")
  })

  it("saves the catalogue with the revision it read, and shows the new revision afterwards", async () => {
    serve((call) => {
      if (call.method === "POST" && call.path === "/api/v1/admin/catalogue") {
        return { status: 200, body: { ...STATE, revision: 8 } }
      }
      return readState(call)
    })
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
    await waitFor(() => expect(calls.some((call) => call.path === "/api/v1/admin/catalogue")).toBe(true))
    const write = calls.find((call) => call.path === "/api/v1/admin/catalogue")!
    expect(write.body).toMatchObject({ revision: 7 })
    const document = (write.body as { catalogue: { providers: Record<string, { base_url: string }>; models: unknown[] } }).catalogue
    expect(document.providers.omniroute.base_url).toBe("https://omniroute.example/v1")
    expect(document.models).toHaveLength(2)
    // Fields the form does not edit are sent back unchanged: a save never drops them.
    const first = (document.models as Array<Record<string, unknown>>)[0]
    expect(first.variants).toEqual({ high: { reasoning_effort: "high" } })
    expect(first.max_message_tokens).toBe(4000)
    expect(first.supports_parallel_tool_calls).toBe(false)
    expect(first.thinking).toBe("medium")
    expect(first.reasoning_history).toBe("omit")
    expect(write.headers["x-assistant-request"]).toBe("1")
    expect(await screen.findByText(/Enregistré/)).toBeTruthy()
  })

  it("says the settings moved and shows what it now holds when a write loses its revision", async () => {
    serve((call) => {
      if (call.method === "POST" && call.path === "/api/v1/admin/catalogue") {
        return { status: 409, problem: true, body: { code: "settings_changed", errors: [{ code: "admin", path: "", message: "settings are at revision 9" }] } }
      }
      return readState(call)
    })
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
    expect(await screen.findByText(/Les réglages ont changé depuis votre lecture/)).toBeTruthy()
    // The page read the state again, so the owner sees the new revision before retrying.
    expect(calls.filter((call) => call.path === "/api/v1/admin").length).toBeGreaterThan(1)
  })

  it("refuses an invalid document with the field the server named", async () => {
    serve((call) => {
      if (call.method === "POST" && call.path === "/api/v1/admin/catalogue") {
        return {
          status: 422, problem: true,
          body: { code: "invalid", errors: [{ code: "invalid_base_url", path: "/providers/omniroute/base_url", message: "expected an absolute http or https URL" }] },
        }
      }
      return readState(call)
    })
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
    expect(await screen.findByText(/\/providers\/omniroute\/base_url/)).toBeTruthy()
  })

  it("stores a key once and says it will never be shown again", async () => {
    serve((call) => {
      if (call.path === "/api/v1/admin/providers/omniroute/key" && call.method === "POST") {
        return { status: 200, body: { provider: "omniroute", credential: "stored", replaced: false } }
      }
      return readState(call)
    })
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    const key = document.querySelector("[data-provider-key]") as HTMLInputElement
    fireEvent.change(key, { target: { value: "sk-very-secret" } })
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer la clé/ }))
    await waitFor(() => expect(calls.some((call) => call.path.endsWith("/key"))).toBe(true))
    const write = calls.find((call) => call.path.endsWith("/key"))!
    expect(write.body).toEqual({ api_key: "sk-very-secret" })
    // The field is cleared: a key is never kept in the page after it is sent.
    await waitFor(() => expect((document.querySelector("[data-provider-key]") as HTMLInputElement).value).toBe(""))
    expect(await screen.findByText(/Clé enregistrée/)).toBeTruthy()
    expect(document.body.textContent).not.toContain("sk-very-secret")
  })

  it("asks for consent, and carries it, when a stored key would move to another address", async () => {
    const write = { status: 200, body: { ...STATE, revision: 8 } }
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue" ? write : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    // Moving a connection whose key is stored to another address needs the owner's consent.
    fireEvent.change(document.querySelector("[data-provider-url]") as HTMLInputElement, {
      target: { value: "https://elsewhere.example/v1" },
    })
    expect(await screen.findByText("Une clé utilisable serait envoyée ailleurs")).toBeTruthy()
    fireEvent.click(document.querySelector("[data-confirm-redirect]") as HTMLInputElement)
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
    await waitFor(() => expect(calls.some((call) => call.path === "/api/v1/admin/catalogue")).toBe(true))
    expect(
      (calls.find((call) => call.path === "/api/v1/admin/catalogue")!.body as { confirm_redirect: boolean })
        .confirm_redirect,
    ).toBe(true)
  })

  it("asks for consent when a connection keyed by its environment variable names another variable", async () => {
    const environment = { ...STATE, providers: STATE.providers.map((provider) => ({ ...provider, credential: "environment" })) }
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue"
      ? { status: 200, body: { ...environment, revision: 8 } }
      : call.method === "GET" && call.path === "/api/v1/admin" ? { status: 200, body: environment } : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    expect(screen.queryByText("Une clé utilisable serait envoyée ailleurs")).toBeNull()
    fireEvent.change(document.querySelector("[data-provider-env]") as HTMLInputElement, {
      target: { value: "OPENAI_API_KEY" },
    })
    expect(await screen.findByText("Une clé utilisable serait envoyée ailleurs")).toBeTruthy()
    fireEvent.click(document.querySelector("[data-confirm-redirect]") as HTMLInputElement)
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
    await waitFor(() => expect(calls.some((call) => call.path === "/api/v1/admin/catalogue")).toBe(true))
    expect(
      (calls.find((call) => call.path === "/api/v1/admin/catalogue")!.body as { confirm_redirect: boolean })
        .confirm_redirect,
    ).toBe(true)
  })

  it("sends no consent when the address of a keyed connection is unchanged", async () => {
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue" ? { status: 200, body: { ...STATE, revision: 8 } } : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
    await waitFor(() => expect(calls.some((call) => call.path === "/api/v1/admin/catalogue")).toBe(true))
    expect(
      (calls.find((call) => call.path === "/api/v1/admin/catalogue")!.body as { confirm_redirect: boolean })
        .confirm_redirect,
    ).toBe(false)
  })

  it("refuses a save that would move a stored key without the consent, and names the connection", async () => {
    serve((call) => {
      if (call.method === "POST" && call.path === "/api/v1/admin/catalogue") {
        return {
          status: 409, problem: true,
          body: {
            code: "redirect_unconfirmed",
            errors: [{ code: "redirect_unconfirmed", path: "/providers/omniroute/base_url", message: "a key is already stored for omniroute at another address" }],
          },
        }
      }
      return readState(call)
    })
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    fireEvent.change(document.querySelector("[data-provider-url]") as HTMLInputElement, { target: { value: "https://elsewhere.example/v1" } })
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
    expect(await screen.findByText(/cochez la confirmation avant d’enregistrer/)).toBeTruthy()
  })

  it("tests a connection and lists what it announces, marking what is already declared", async () => {
    serve((call) => {
      if (call.path === "/api/v1/admin/providers/omniroute/test") {
        return { status: 200, body: { provider: "omniroute", ok: true, status: 200, models: 2, elapsed_ms: 42 } }
      }
      if (call.path === "/api/v1/admin/providers/omniroute/models") {
        return {
          status: 200,
          body: {
            provider: "omniroute", ok: true, models: [
              { id: "combo/deepseek-v4-flash", supports_tools: true, declared: true },
              { id: "combo/new-thing", supports_tools: false, declared: false },
            ],
          },
        }
      }
      return readState(call)
    })
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    fireEvent.click(screen.getByRole("button", { name: /Tester et lister les modèles/ }))
    expect(await screen.findByText(/Connexion établie en 42 ms, 2 modèle\(s\) annoncé\(s\)/)).toBeTruthy()
    expect(await screen.findByText("combo/new-thing")).toBeTruthy()
    // Importing adds only what the owner ticked, in the draft the save will send.
    fireEvent.click(screen.getByRole("checkbox", { name: "combo/new-thing" }))
    fireEvent.click(screen.getByRole("button", { name: /Ajouter la sélection/ }))
    expect(await screen.findByText(/1 modèle\(s\) ajouté\(s\) au brouillon/)).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
    await waitFor(() => expect(calls.some((call) => call.path === "/api/v1/admin/catalogue")).toBe(true))
    const document = (calls.find((call) => call.path === "/api/v1/admin/catalogue")!.body as { catalogue: { models: Array<{ model: string }> } }).catalogue
    expect(document.models.map((model) => model.model)).toContain("combo/new-thing")
  })

  it("names the decision layer as a decision, never as a conversation model", async () => {
    serve(readState)
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    fireEvent.click(screen.getByRole("tab", { name: "Affectations" }))
    expect(await screen.findByText("Décision")).toBeTruthy()
    expect(screen.getByText(/n’est jamais un modèle de conversation/)).toBeTruthy()
    expect(screen.getByText("Assistant (défaut)")).toBeTruthy()
    // The layer offers only enabled catalogue aliases that speak its API (systemone for Décision),
    // so it never names something absent or a model the engine would refuse.
    const layer = screen.getByLabelText("Modèle de la couche Décision") as HTMLSelectElement
    expect([...layer.options].map((option) => option.value)).toEqual([
      "omniroute/openrouter/typesafe/jev-1.14",
    ])
  })

  it("saves assignments and reports that the next conversations use them", async () => {
    serve((call) => {
      if (call.path === "/api/v1/admin/assignments") return { status: 200, body: { ...STATE, revision: 8 } }
      return readState(call)
    })
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    fireEvent.click(screen.getByRole("tab", { name: "Affectations" }))
    fireEvent.click(await screen.findByRole("button", { name: /Enregistrer les affectations/ }))
    await waitFor(() => expect(calls.some((call) => call.path === "/api/v1/admin/assignments")).toBe(true))
    const write = calls.find((call) => call.path === "/api/v1/admin/assignments")!
    expect(write.body).toMatchObject({ revision: 7 })
    const document = (write.body as { assignments: { layers: Record<string, { model: string }> } }).assignments
    expect(document.layers.instinct.model).toBe("omniroute/openrouter/typesafe/jev-1.14")
    expect(await screen.findByText(/Affectations enregistrées/)).toBeTruthy()
  })

  it("reads the dependencies of the model the owner names, not of a connection", async () => {
    serve((call) => {
      if (call.path.startsWith("/api/v1/admin/models/usage")) {
        return {
          status: 200,
          body: {
            alias: "omniroute/openrouter/typesafe/jev-1.14",
            roles: ["layers.instinct"],
            personas: [],
            workflows: ["tri"],
            conversations: 2,
          },
        }
      }
      return readState(call)
    })
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    fireEvent.click(screen.getByRole("tab", { name: "Diagnostic" }))
    const picker = (await screen.findByLabelText("Modèle")) as HTMLSelectElement
    // The list is every enabled alias, so a removal question can be asked about the right one.
    expect([...picker.options].map((option) => option.value)).toEqual([
      "omniroute/combo/deepseek-v4-flash",
      "omniroute/openrouter/typesafe/jev-1.14",
    ])
    fireEvent.change(picker, { target: { value: "omniroute/openrouter/typesafe/jev-1.14" } })
    fireEvent.click(screen.getByRole("button", { name: /Lire ses dépendances/ }))
    await waitFor(() => expect(calls.some((call) => call.path.startsWith("/api/v1/admin/models/usage"))).toBe(true))
    expect(calls.find((call) => call.path.startsWith("/api/v1/admin/models/usage"))!.path).toContain(
      encodeURIComponent("omniroute/openrouter/typesafe/jev-1.14"),
    )
    // The role is shown by its human name, so "layers.instinct" reads as the decision layer.
    expect(await screen.findByText("couche Décision")).toBeTruthy()
    expect(screen.getByText("tri")).toBeTruthy()
  })

  it("shows which extra headers a connection has, and sends none of them back", async () => {
    serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue" ? { status: 200, body: { ...STATE, revision: 8 } } : readState(call)))
    render(<Admin onSignedOut={signedOut} />)
    await screen.findByText("OmniRoute du homelab")
    // The names are visible; the values never are, and the page says so.
    expect(await screen.findByText(/En-têtes supplémentaires de cette connexion : X-Title/)).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
    await waitFor(() => expect(calls.some((call) => call.path === "/api/v1/admin/catalogue")).toBe(true))
    const document = (calls.find((call) => call.path === "/api/v1/admin/catalogue")!.body as {
      catalogue: { providers: Record<string, { headers?: Record<string, string> }> }
    }).catalogue
    // Omitted, not emptied: the engine keeps the stored values, which the page never saw.
    expect(document.providers.omniroute.headers).toBeUndefined()
  })

  it("warns when the runtime's files no longer match the stored document", async () => {
    serve((call) => (call.path === "/api/v1/admin" ? { status: 200, body: { ...STATE, files_in_sync: false } } : undefined))
    render(<Admin onSignedOut={signedOut} />)
    expect(await screen.findByText(/ne correspondent plus au document enregistré/)).toBeTruthy()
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
      fireEvent.click(screen.getByRole("button", { name: /Tester et lister les modèles/ }))
      await screen.findByRole("checkbox", { name: "combo/alpha" })
    }
    const saved = () => (calls.find((call) => call.path === "/api/v1/admin/catalogue")!.body as { catalogue: { models: Array<Record<string, unknown>> } }).catalogue.models

    it("adds only the models the owner selected, with what the provider announced", async () => {
      discover()
      await open()
      // A model that is already declared is shown as declared and cannot be selected again.
      expect((screen.getByRole("checkbox", { name: "combo/deepseek-v4-flash" }) as HTMLInputElement).disabled).toBe(true)
      fireEvent.click(screen.getByRole("checkbox", { name: "combo/alpha" }))
      expect(screen.getByText(/1 modèle sélectionné/)).toBeTruthy()
      fireEvent.click(screen.getByRole("button", { name: /Ajouter la sélection/ }))
      expect(await screen.findByText(/1 modèle\(s\) ajouté\(s\) au brouillon/)).toBeTruthy()
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
      await waitFor(() => expect(calls.some((call) => call.path === "/api/v1/admin/catalogue")).toBe(true))
      const models = saved()
      expect(models.map((model) => model.model)).toEqual(["combo/deepseek-v4-flash", "openrouter/typesafe/jev-1.14", "combo/alpha"])
      expect(models[2]).toMatchObject({ provider: "omniroute", api: "chat", context_window: 64000, max_output_tokens: 8000, supports_tools: true, enabled: true })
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

    it("refuses an import that would pass the 512 models the engine accepts", async () => {
      const bulk = Array.from({ length: 510 }, (_, at) => ({ ...STATE.models[0], alias: `omniroute/bulk/${at}`, model: `bulk/${at}`, used_by: [] }))
      discover({ ...STATE, models: [STATE.models[0], ...bulk] })
      await open()
      fireEvent.click(screen.getByRole("button", { name: /Sélectionner les modèles visibles/ }))
      fireEvent.click(screen.getByRole("button", { name: /Ajouter la sélection/ }))
      expect(await screen.findByText(/dépasserait la limite de 512 modèles/)).toBeTruthy()
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
      await waitFor(() => expect(calls.some((call) => call.path === "/api/v1/admin/catalogue")).toBe(true))
      expect(saved()).toHaveLength(511)
    })
  })

  describe("independent drafts", () => {
    it("keeps an unsaved catalogue edit when the assignments are saved", async () => {
      serve((call) => (call.path === "/api/v1/admin/assignments" ? { status: 200, body: { ...STATE, revision: 8 } } : readState(call)))
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      fireEvent.change(document.querySelector("[data-provider-label]") as HTMLInputElement, { target: { value: "Autre nom" } })
      fireEvent.click(screen.getByRole("tab", { name: "Affectations" }))
      fireEvent.click(await screen.findByRole("button", { name: /Enregistrer les affectations/ }))
      await screen.findByText(/Affectations enregistrées/)
      fireEvent.click(screen.getByRole("tab", { name: "Fournisseurs" }))
      expect((document.querySelector("[data-provider-label]") as HTMLInputElement).value).toBe("Autre nom")
    })

    it("keeps an unsaved assignment edit when the catalogue is saved", async () => {
      serve((call) => (call.path === "/api/v1/admin/catalogue" && call.method === "POST" ? { status: 200, body: { ...STATE, revision: 8 } } : readState(call)))
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      fireEvent.click(screen.getByRole("tab", { name: "Affectations" }))
      fireEvent.change(await screen.findByLabelText("Rôle par défaut"), { target: { value: "coordinator" } })
      fireEvent.click(screen.getByRole("tab", { name: "Fournisseurs" }))
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
      await screen.findByText(/Enregistré :/)
      fireEvent.click(screen.getByRole("tab", { name: "Affectations" }))
      expect((screen.getByLabelText("Rôle par défaut") as HTMLInputElement).value).toBe("coordinator")
    })

    it("keeps an unsaved assignment edit when a catalogue save loses its revision", async () => {
      serve((call) => (call.path === "/api/v1/admin/catalogue" && call.method === "POST"
        ? { status: 409, problem: true, body: { code: "settings_changed", errors: [{ code: "admin", path: "", message: "settings are at revision 9" }] } }
        : readState(call)))
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      fireEvent.click(screen.getByRole("tab", { name: "Affectations" }))
      fireEvent.change(await screen.findByLabelText("Rôle par défaut"), { target: { value: "coordinator" } })
      fireEvent.click(screen.getByRole("tab", { name: "Fournisseurs" }))
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
      await screen.findByText(/Les réglages ont changé/)
      fireEvent.click(screen.getByRole("tab", { name: "Affectations" }))
      expect((screen.getByLabelText("Rôle par défaut") as HTMLInputElement).value).toBe("coordinator")
    })

    it("keeps both drafts when a key is stored", async () => {
      serve((call) => (call.path === "/api/v1/admin/providers/omniroute/key" ? { status: 200, body: { provider: "omniroute", credential: "stored", replaced: true } } : readState(call)))
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      fireEvent.change(document.querySelector("[data-provider-label]") as HTMLInputElement, { target: { value: "Autre nom" } })
      fireEvent.click(screen.getByRole("tab", { name: "Affectations" }))
      fireEvent.change(await screen.findByLabelText("Rôle par défaut"), { target: { value: "coordinator" } })
      fireEvent.click(screen.getByRole("tab", { name: "Fournisseurs" }))
      fireEvent.change(document.querySelector("[data-provider-key]") as HTMLInputElement, { target: { value: "sk-new" } })
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer la clé/ }))
      await screen.findByText(/Clé remplacée/)
      expect((document.querySelector("[data-provider-label]") as HTMLInputElement).value).toBe("Autre nom")
      fireEvent.click(screen.getByRole("tab", { name: "Affectations" }))
      expect((screen.getByLabelText("Rôle par défaut") as HTMLInputElement).value).toBe("coordinator")
    })
  })

  describe("validation before sending", () => {
    const catalogueWrites = () => calls.filter((call) => call.method === "POST" && call.path === "/api/v1/admin/catalogue")
    const lastId = () => [...document.querySelectorAll("[data-provider-id]")].at(-1) as HTMLInputElement

    it("refuses a provider without an identifier, at its row, without sending anything", async () => {
      serve(readState)
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      fireEvent.click(screen.getByRole("button", { name: /Ajouter un fournisseur/ }))
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
      expect(await screen.findByText("Identifiant requis : une connexion sans identifiant ne peut pas être enregistrée.")).toBeTruthy()
      expect(catalogueWrites()).toHaveLength(0)
    })

    it("refuses two providers with the same identifier", async () => {
      serve(readState)
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      fireEvent.click(screen.getByRole("button", { name: /Ajouter un fournisseur/ }))
      fireEvent.change(lastId(), { target: { value: "omniroute" } })
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
      expect((await screen.findAllByText(/Identifiant déjà utilisé par une autre connexion/)).length).toBe(2)
      expect(catalogueWrites()).toHaveLength(0)
    })

    it("refuses a model declared twice under the same alias, and a model without an identifier", async () => {
      serve(readState)
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      fireEvent.click(screen.getByRole("tab", { name: "Modèles" }))
      fireEvent.click(await screen.findByRole("button", { name: /Déclarer un modèle/ }))
      fireEvent.click(screen.getByRole("button", { name: /^Enregistrer$/ }))
      expect(await screen.findByText("Identifiant distant requis.")).toBeTruthy()
      const ids = document.querySelectorAll("[data-model-id]")
      fireEvent.change(ids[ids.length - 1], { target: { value: "combo/deepseek-v4-flash" } })
      fireEvent.click(screen.getByRole("button", { name: /^Enregistrer$/ }))
      expect((await screen.findAllByText(/Alias déjà déclaré/)).length).toBe(2)
      expect(catalogueWrites()).toHaveLength(0)
    })

    it("removes a provider with its models only after a confirmation", async () => {
      serve((call) => (call.method === "POST" && call.path === "/api/v1/admin/catalogue" ? { status: 200, body: { ...STATE, revision: 8 } } : readState(call)))
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      fireEvent.click(screen.getByRole("button", { name: /Retirer ce fournisseur/ }))
      expect(screen.getByText(/et ses 2 modèles/)).toBeTruthy()
      fireEvent.click(screen.getByRole("button", { name: /Annuler le retrait/ }))
      expect(screen.getByText("OmniRoute du homelab")).toBeTruthy()
      fireEvent.click(screen.getByRole("button", { name: /Retirer ce fournisseur/ }))
      fireEvent.click(screen.getByRole("button", { name: /Confirmer le retrait/ }))
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
      await waitFor(() => expect(catalogueWrites()).toHaveLength(1))
      expect(catalogueWrites()[0].body).toMatchObject({ catalogue: { providers: {}, models: [] } })
    })
  })

  describe("roles and layers", () => {
    const assignmentsWrite = () => calls.find((call) => call.method === "POST" && call.path === "/api/v1/admin/assignments")!
    const documentOf = () => (assignmentsWrite().body as { assignments: Record<string, any> }).assignments
    const open = async (state: unknown = STATE) => {
      serve((call) => (call.path === "/api/v1/admin/assignments" ? { status: 200, body: { ...STATE, revision: 8 } } : call.path === "/api/v1/admin" ? { status: 200, body: state } : undefined))
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      fireEvent.click(screen.getByRole("tab", { name: "Affectations" }))
      await screen.findByText("Couches")
    }

    it("adds a layer that is not yet present and removes one back to inheritance", async () => {
      await open()
      // No enabled fim model: the completion layer cannot be added on a model that would be refused.
      expect((screen.getByRole("button", { name: /Réflexe/ }) as HTMLButtonElement).disabled).toBe(true)
      fireEvent.click(screen.getByRole("button", { name: /Réflexion d’arrière-plan/ }))
      fireEvent.click(screen.getByRole("button", { name: "Retirer la couche Décision" }))
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les affectations/ }))
      await waitFor(() => expect(assignmentWritesSeen()).toBe(true))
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
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les affectations/ }))
      await waitFor(() => expect(assignmentWritesSeen()).toBe(true))
      expect(documentOf().agents).toEqual({
        assistant: { model: "omniroute/combo/deepseek-v4-flash", variant: "high" },
        researcher: { model: "omniroute/combo/deepseek-v4-flash", variant: "high" },
      })
    })

    it("refuses a role that already exists and states the real priority order", async () => {
      await open()
      fireEvent.change(screen.getByLabelText("Nom du nouveau rôle"), { target: { value: "assistant" } })
      fireEvent.click(screen.getByRole("button", { name: /Ajouter le rôle/ }))
      expect(await screen.findByText(/Le rôle assistant existe déjà/)).toBeTruthy()
      expect(screen.getByText(/l’affectation du rôle, puis le modèle que nomme la définition du persona, puis le rôle par défaut/)).toBeTruthy()
    })

    const assignmentWritesSeen = () => calls.some((call) => call.method === "POST" && call.path === "/api/v1/admin/assignments")

    it("omits the workflow decision model when none is chosen and offers the built-in default", async () => {
      await open({ ...STATE, workflow_decision: null, workflow_decision_default: "systemone/built-in" })
      const field = screen.getByLabelText("Modèle de décision des workflows") as HTMLSelectElement
      expect([...field.options].map((option) => option.value)).toEqual(["", "omniroute/openrouter/typesafe/jev-1.14"])
      expect(field.options[0].textContent).toBe("Par défaut (systemone/built-in)")
      expect(screen.getByText(/versions approuvées gardent le leur/)).toBeTruthy()
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les affectations/ }))
      await waitFor(() => expect(assignmentWritesSeen()).toBe(true))
      expect("workflow_decision" in documentOf()).toBe(false)
    })

    it("sends the workflow decision model the owner chose, and shows the stored one", async () => {
      await open({ ...STATE, workflow_decision: "omniroute/openrouter/typesafe/jev-1.14", workflow_decision_default: "systemone/built-in" })
      const field = screen.getByLabelText("Modèle de décision des workflows") as HTMLSelectElement
      expect(field.value).toBe("omniroute/openrouter/typesafe/jev-1.14")
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les affectations/ }))
      await waitFor(() => expect(assignmentWritesSeen()).toBe(true))
      expect(documentOf().workflow_decision).toBe("omniroute/openrouter/typesafe/jev-1.14")
    })
  })

  describe("a first import that did not succeed", () => {
    const problem = "models.json : JSON illisible à la ligne 3"
    const catalogueBody = () => calls.find((call) => call.method === "POST" && call.path === "/api/v1/admin/catalogue")!.body as { confirm_import: boolean }

    it("shows the problem and sends the confirmation only once the owner gave it", async () => {
      serve((call) => {
        if (call.method === "POST" && call.path === "/api/v1/admin/catalogue") {
          const confirmed = (call.body as { confirm_import: boolean }).confirm_import
          return confirmed
            ? { status: 200, body: { ...STATE, revision: 8 } }
            : { status: 409, problem: true, body: { code: "import_unconfirmed", errors: [] } }
        }
        return call.path === "/api/v1/admin" ? { status: 200, body: { ...STATE, import_problem: problem } } : undefined
      })
      render(<Admin onSignedOut={signedOut} />)
      expect(await screen.findByText(problem)).toBeTruthy()
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
      await screen.findByText(/cochez la confirmation de remplacement des fichiers/)
      expect(catalogueBody().confirm_import).toBe(false)
      fireEvent.click(await screen.findByRole("checkbox", { name: /Je confirme remplacer/ }))
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
      await waitFor(() => expect(calls.filter((call) => call.method === "POST")).toHaveLength(2))
      expect((calls.filter((call) => call.method === "POST")[1].body as { confirm_import: boolean }).confirm_import).toBe(true)
    })

    it("explains a refusal for an unconfirmed import", async () => {
      serve((call) => {
        if (call.method === "POST" && call.path === "/api/v1/admin/catalogue") {
          return { status: 409, problem: true, body: { code: "import_unconfirmed", errors: [{ code: "import_unconfirmed", path: "", message: "files not importable" }] } }
        }
        return call.path === "/api/v1/admin" ? { status: 200, body: { ...STATE, import_problem: problem } } : undefined
      })
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText(problem)
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les fournisseurs et les modèles/ }))
      expect(await screen.findByText(/cochez la confirmation de remplacement des fichiers/)).toBeTruthy()
    })

    it("shows no warning when the import went through", async () => {
      serve(readState)
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      expect(screen.queryByRole("checkbox", { name: /Je confirme remplacer/ })).toBeNull()
    })
  })

  describe("named secrets", () => {
    it("lists, stores and deletes secrets, and never shows a value again", async () => {
      const SECRET = "sk-secret-never-in-the-dom-0009"
      let items = [{ name: "telegram_bot_token", set_at: "2026-12-20T09:00:00Z" }]
      serve((call) => {
        if (call.path === "/api/v1/admin/secrets" && call.method === "GET") return { status: 200, body: { items, state: "unlocked" } }
        if (call.path === "/api/v1/admin/secrets/gateway_token" && call.method === "PUT") {
          items = [...items, { name: "gateway_token", set_at: "2026-12-20T10:00:00Z" }]
          return { status: 204 }
        }
        if (call.path === "/api/v1/admin/secrets/telegram_bot_token" && call.method === "DELETE") {
          items = items.filter((item) => item.name !== "telegram_bot_token")
          return { status: 204 }
        }
        return readState(call)
      })
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      fireEvent.click(screen.getByRole("tab", { name: "Secrets" }))
      expect(await screen.findByText("telegram_bot_token")).toBeTruthy()
      expect(screen.getByText("Coffre : déverrouillé")).toBeTruthy()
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
      fireEvent.click(screen.getByRole("button", { name: /Supprimer le secret telegram_bot_token/ }))
      fireEvent.click(await screen.findByRole("button", { name: /Confirmer la suppression/ }))
      await waitFor(() => expect(calls.some((call) => call.method === "DELETE" && call.path === "/api/v1/admin/secrets/telegram_bot_token")).toBe(true))
      await waitFor(() => expect(screen.queryByText("telegram_bot_token")).toBeNull())
    })

    it.each([
      ["locked:key_missing", "verrouillé : clé absente"],
      ["locked:key_wrong", "verrouillé : clé incorrecte"],
    ])("shows the locked vault state %s and disables edits", async (state, label) => {
      const items = [{ name: "telegram_bot_token", set_at: "2026-12-20T09:00:00Z" }]
      serve((call) => {
        if (call.path === "/api/v1/admin/secrets" && call.method === "GET") return { status: 200, body: { items, state } }
        return readState(call)
      })
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      fireEvent.click(screen.getByRole("tab", { name: "Secrets" }))
      expect(await screen.findByText(label)).toBeTruthy()
      expect(screen.getByText("telegram_bot_token")).toBeTruthy()
      expect(document.querySelector("[data-vault-state]")?.getAttribute("data-vault-state")).toBe(state)
      expect((document.querySelector("[data-secret-name]") as HTMLInputElement).disabled).toBe(true)
      expect((document.querySelector("[data-secret-value]") as HTMLInputElement).disabled).toBe(true)
      expect((document.querySelector("[data-action=store-secret]") as HTMLButtonElement).disabled).toBe(true)
      expect((document.querySelector("[data-action=delete-secret]") as HTMLButtonElement).disabled).toBe(true)
      expect(document.querySelector("[data-secret-list]")?.textContent).not.toMatch(/secret-value-echo/)
    })
  })

  describe("Telegram et limites", () => {
    const SETTINGS = {
      revision: "sha256:settings-one",
      telegram: {
        quiet_start: "22:00",
        quiet_end: "08:00",
        notify_enabled: false,
        max_per_hour: 6,
        web_url: null,
        digest_at: "08:00",
      },
      auto_tasks: { per_persona: 1, total: 4, per_hour: 6 },
      applies: "restart",
    }

    it("saves the settings with their revision and says a restart applies them", async () => {
      serve((call) => {
        if (call.path === "/api/v1/admin/settings" && call.method === "GET") return { status: 200, body: SETTINGS }
        if (call.path === "/api/v1/admin/settings" && call.method === "PUT") {
          const body = call.body as { telegram: unknown; auto_tasks: unknown }
          return { status: 200, body: { ...SETTINGS, revision: "sha256:settings-two", telegram: body.telegram, auto_tasks: body.auto_tasks, applies: "restart" } }
        }
        return readState(call)
      })
      render(<Admin onSignedOut={signedOut} />)
      await screen.findByText("OmniRoute du homelab")
      fireEvent.click(screen.getByRole("tab", { name: "Telegram et limites" }))
      await waitFor(() => expect(document.querySelector('[data-setting="quiet_start"]')).toBeTruthy())
      expect((document.querySelector('[data-setting="quiet_start"]') as HTMLInputElement).value).toBe("22:00")
      fireEvent.change(document.querySelector('[data-setting="quiet_start"]')!, { target: { value: "21:30" } })
      fireEvent.change(document.querySelector('[data-setting="quiet_end"]')!, { target: { value: "07:15" } })
      fireEvent.click(document.querySelector('[data-setting="notify_enabled"]')!)
      fireEvent.change(document.querySelector('[data-setting="max_per_hour"]')!, { target: { value: "12" } })
      fireEvent.change(document.querySelector('[data-setting="web_url"]')!, { target: { value: "https://assistant.example/" } })
      fireEvent.click(document.querySelector('[data-setting="digest_off"]')!)
      fireEvent.change(document.querySelector('[data-setting="auto_total"]')!, { target: { value: "8" } })
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les réglages/ }))
      await waitFor(() => expect(calls.some((call) => call.method === "PUT" && call.path === "/api/v1/admin/settings")).toBe(true))
      const write = calls.find((call) => call.method === "PUT" && call.path === "/api/v1/admin/settings")!
      expect(write.headers["x-assistant-request"]).toBe("1")
      expect(write.body).toMatchObject({
        revision: "sha256:settings-one",
        telegram: {
          quiet_start: "21:30",
          quiet_end: "07:15",
          notify_enabled: true,
          max_per_hour: 12,
          web_url: "https://assistant.example/",
          digest_at: null,
        },
        auto_tasks: { per_persona: 1, total: 8, per_hour: 6 },
      })
      expect(await screen.findByText(/appliqué au prochain démarrage/)).toBeTruthy()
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
      fireEvent.click(screen.getByRole("tab", { name: "Telegram et limites" }))
      expect(await screen.findByText(/Telegram n’est pas configuré/)).toBeTruthy()
      expect(document.querySelector('[data-setting="quiet_start"]')).toBeNull()
      fireEvent.change(document.querySelector('[data-setting="auto_per_persona"]')!, { target: { value: "3" } })
      fireEvent.click(screen.getByRole("button", { name: /Enregistrer les réglages/ }))
      await waitFor(() => expect(calls.some((call) => call.method === "PUT" && call.path === "/api/v1/admin/settings")).toBe(true))
      const write = calls.find((call) => call.method === "PUT" && call.path === "/api/v1/admin/settings")!
      expect(write.body).toMatchObject({ telegram: null, auto_tasks: { per_persona: 3, total: 4, per_hour: 6 } })
    })
  })

  it("signs the browser out when the session is gone", async () => {
    serve(() => ({ status: 401, problem: true, body: { code: "unauthenticated" } }))
    render(<Admin onSignedOut={signedOut} />)
    await waitFor(() => expect(signedOut).toHaveBeenCalled())
  })
})
