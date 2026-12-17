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
    expect(await screen.findByText("L’adresse change alors qu’une clé est enregistrée")).toBeTruthy()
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
    // Importing adds only what is missing, in the draft the save will send.
    fireEvent.click(screen.getByRole("button", { name: /Ajouter les modèles non déclarés/ }))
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
    // Both selects offer only catalogue aliases, so a role never names something absent.
    const layer = screen.getByLabelText("Modèle de la couche Décision") as HTMLSelectElement
    expect([...layer.options].map((option) => option.value)).toEqual([
      "omniroute/combo/deepseek-v4-flash",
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

  it("signs the browser out when the session is gone", async () => {
    serve(() => ({ status: 401, problem: true, body: { code: "unauthenticated" } }))
    render(<Admin onSignedOut={signedOut} />)
    await waitFor(() => expect(signedOut).toHaveBeenCalled())
  })
})
