// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { FirstRun } from "./first-run"
import { needsFirstRun } from "./shared"
import { adminState } from "../admin-api"
import { OMNIROUTE, chatModel, fakeHome, type Call, type Options } from "./first-run-host"

const signedOut = vi.fn()
const done = vi.fn()

beforeEach(() => {
  Element.prototype.getAnimations ??= () => []
  location.hash = ""
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  signedOut.mockReset()
  done.mockReset()
})

const start = async (options: Options = {}) => {
  const host = fakeHome(options)
  render(<FirstRun onSignedOut={signedOut} onDone={done} />)
  return host
}
/** Every write, the connection tests and the model listings, in the order the page made them. */
const sent = (calls: Call[]) => calls.filter((c) => c.method !== "GET" || c.path.endsWith("/models")).map((c) => `${c.method} ${c.path.replace("/api/v1/admin", "")}`)
const preset = async (name: RegExp | string) => fireEvent.click(await screen.findByRole("radio", { name }))
const typeKey = (value: string) => fireEvent.change(screen.getByLabelText(/^Clé/), { target: { value } })
const button = (name: RegExp | string) => screen.getByRole("button", { name }) as HTMLButtonElement
const post = (calls: Call[], path: string) => calls.filter((c) => c.method === "POST" && c.path === `/api/v1/admin${path}`)
const SONNET = "omniroute/combo/claude-sonnet-5-5"
const pickSonnet = async () => {
  fireEvent.click(await screen.findByRole("button", { name: /combo/ }))
  fireEvent.click(await screen.findByRole("radio", { name: /claude-sonnet-5-5/ }))
}

async function testedOmniroute(options: Options = {}) {
  const host = await start(options)
  await preset(/OmniRoute/)
  typeKey("sk-test-123")
  fireEvent.click(button("Tester la connexion"))
  await screen.findByText(/Connexion réussie/)
  return host
}

const working = { providers: [{ ...OMNIROUTE, credential: "stored" }], models: [chatModel("omniroute", "m")], agents: [{ role: "assistant", model: "omniroute/m" }] }

describe("when the first-run flow is needed", () => {
  const state = (patch: Record<string, unknown>) => adminState({ revision: 1, providers: [], models: [], agents: [], layers: [], default_agent: "assistant", ...patch })!

  it("is needed on an empty home and on one whose default role has no usable chat model", () => {
    expect(needsFirstRun(state({}))).toBe(true)
    // A key but no model assigned to the default role.
    expect(needsFirstRun(state({ providers: working.providers, models: working.models }))).toBe(true)
    // The default role names a model that is switched off, a decision model, a model of a connection that is off
    // or one that names a key variable and has no key.
    expect(needsFirstRun(state({ ...working, models: [chatModel("omniroute", "m", { enabled: false })] }))).toBe(true)
    expect(needsFirstRun(state({ ...working, models: [chatModel("omniroute", "m", { api: "systemone" })] }))).toBe(true)
    expect(needsFirstRun(state({ ...working, providers: [{ ...OMNIROUTE, credential: "missing" }] }))).toBe(true)
    expect(needsFirstRun(state({ ...working, providers: [{ ...OMNIROUTE, enabled: false, credential: "stored" }], models: [chatModel("omniroute", "m", { provider_enabled: false })] }))).toBe(true)
  })

  it("is not needed once a chat model with a usable connection serves the default role, with or without the decision layer", () => {
    expect(needsFirstRun(state(working))).toBe(false)
    expect(needsFirstRun(state({ ...working, providers: [{ ...OMNIROUTE, credential: "environment" }] }))).toBe(false)
    expect(needsFirstRun(state({ ...working, layers: [{ role: "instinct", model: "omniroute/none" }] }))).toBe(false)
    // A keyless local server has no credential to show: its enabled model is what makes it usable.
    expect(needsFirstRun(state({ ...working, providers: [{ ...OMNIROUTE, credential: "missing", api_key_env: undefined }] }))).toBe(false)
  })
})

describe("the first-run flow", () => {
  it("walks preset and key, test, model choice and the Coordinator by calling the existing endpoints in order", async () => {
    const { calls } = await testedOmniroute()
    expect(sent(calls)).toEqual(["POST /catalogue", "POST /providers/omniroute/key", "POST /providers/omniroute/test"])
    const [catalogue] = post(calls, "/catalogue")
    expect(catalogue.body).toMatchObject({
      revision: 1, confirm_redirect: false,
      catalogue: { version: 1, providers: { omniroute: { label: "OmniRoute", base_url: "https://omniroute.example/v1", api_key_env: "OMNIROUTE_API_KEY", catalog_format: "omniroute", proxy: true, enabled: true } }, models: [] },
    })
    const [key] = post(calls, "/providers/omniroute/key")
    expect(key.body).toEqual({ api_key: "sk-test-123" })
    // The key is typed once and never kept in the page: the field is empty again and no other request carries it.
    expect((screen.getByLabelText(/^Clé/) as HTMLInputElement).value).toBe("")
    expect(JSON.stringify(calls.filter((c) => c !== key).map((c) => c.body))).not.toContain("sk-test-123")

    fireEvent.click(button("Continuer"))
    await screen.findByRole("heading", { name: "Choisissez un modèle" })
    await screen.findByRole("radiogroup", { name: "Modèle de conversation" })
    expect(sent(calls).slice(3)).toEqual(["GET /providers/omniroute/models"])

    // Nothing is chosen for the owner, and Continuer waits for a choice.
    expect(screen.queryAllByRole("radio", { checked: true })).toHaveLength(0)
    expect(button("Continuer").disabled).toBe(true)
    await pickSonnet()
    expect(button("Continuer").disabled).toBe(false)
    fireEvent.click(button("Continuer"))
    await screen.findByRole("heading", { name: "Parlez au Coordinateur" })

    expect(sent(calls).slice(4)).toEqual(["POST /catalogue", "POST /assignments"])
    const [, saveModel] = post(calls, "/catalogue")
    expect(saveModel.body).toMatchObject({ revision: 2, confirm_redirect: false })
    const saved = (saveModel.body as { catalogue: { providers: Record<string, unknown>; models: Record<string, unknown>[] } }).catalogue
    expect(Object.keys(saved.providers)).toEqual(["omniroute"])
    // Only what the provider announced is written: the other capabilities stay unknown.
    expect(saved.models).toEqual([{ provider: "omniroute", model: "combo/claude-sonnet-5-5", api: "chat", enabled: true, supports_tools: true, capability_sources: { supports_tools: "provider" } }])
    expect(post(calls, "/assignments")[0].body).toEqual({
      revision: 3,
      assignments: { version: 1, default_agent: "assistant", agents: { assistant: { model: SONNET }, coordinator: { model: SONNET } }, layers: {} },
    })
  })

  it("opens the Coordinator's conversation from the last step, and states that the decision layer is optional", async () => {
    await start({ home: working })
    await screen.findByRole("heading", { name: "Parlez au Coordinateur" })
    expect(screen.getByText(/La couche Décision \(SystemOne\) est facultative/)).toBeTruthy()
    expect(button("Parler au Coordinateur").disabled).toBe(false)
    fireEvent.click(button("Parler au Coordinateur"))
    expect(location.hash).toBe("#conversation/coordinator")
    expect(done).toHaveBeenCalledTimes(1)
  })

  it("never asks for the decision layer, and keeps the other roles, the layers and the decision model it does not touch", async () => {
    const { calls } = await start({
      home: {
        providers: [{ ...OMNIROUTE, credential: "stored" }],
        models: [chatModel("omniroute", "gone", { enabled: false }), chatModel("omniroute", "keep"), chatModel("omniroute", "judge", { api: "systemone" })],
        agents: [{ role: "assistant", model: "omniroute/gone" }, { role: "reviewer", model: "omniroute/keep", variant: "high" }],
        layers: [{ role: "instinct", model: "omniroute/judge" }],
        workflow_decision: "omniroute/judge",
      },
    })
    await screen.findByRole("heading", { name: "Choisissez un modèle" })
    expect(screen.queryByText(/SystemOne|Décision/)).toBeNull()
    await pickSonnet()
    fireEvent.click(button("Continuer"))
    await screen.findByRole("heading", { name: "Parlez au Coordinateur" })
    expect(post(calls, "/assignments")[0].body).toMatchObject({
      assignments: {
        default_agent: "assistant", workflow_decision: "omniroute/judge",
        agents: { assistant: { model: SONNET }, coordinator: { model: SONNET }, reviewer: { model: "omniroute/keep", variant: "high" } },
        layers: { instinct: { model: "omniroute/judge" } },
      },
    })
    // The models already declared travel with the new one: the save adds, never replaces.
    const saved = (post(calls, "/catalogue")[0].body as { catalogue: { models: { model: string }[] } }).catalogue.models.map((m) => m.model)
    expect(saved).toEqual(["gone", "keep", "judge", "combo/claude-sonnet-5-5"])
  })

  it("shows a failed test as an error and stays on the first step without listing any model", async () => {
    const { calls } = await start({ testOk: false })
    await preset(/OmniRoute/)
    typeKey("sk-wrong")
    fireEvent.click(button("Tester la connexion"))
    const result = await screen.findByText(/401/)
    expect(result.textContent).toContain("clé refusée")
    expect(button("Continuer").disabled).toBe(true)
    expect(calls.some((c) => c.path.endsWith("/models"))).toBe(false)
    expect(screen.getByRole("heading", { name: "Connectez un fournisseur" })).toBeTruthy()
  })

  it("needs a key to test a preset that names one, and none for a local server", async () => {
    const { calls } = await start()
    await preset(/OmniRoute/)
    expect(button("Tester la connexion").disabled).toBe(true)
    await preset(/Ollama/)
    expect(screen.queryByLabelText(/^Clé/)).toBeNull()
    expect(screen.getByText(/Serveur local : pas de clé/)).toBeTruthy()
    fireEvent.click(button("Tester la connexion"))
    await screen.findByText(/Connexion réussie/)
    expect(sent(calls)).toEqual(["POST /catalogue", "POST /providers/ollama/test"])
  })

  it("starts a custom connection from a blank form: the owner names it and gives its address", async () => {
    const { calls } = await start()
    await preset(/personnalisé/)
    fireEvent.change(screen.getByLabelText("Identifiant"), { target: { value: "maison" } })
    fireEvent.change(screen.getByLabelText("Adresse"), { target: { value: "http://10.0.0.5:8080/v1" } })
    expect(button("Tester la connexion").disabled).toBe(false)
    fireEvent.click(button("Tester la connexion"))
    await screen.findByText(/Connexion réussie/)
    const body = post(calls, "/catalogue")[0].body as { catalogue: { providers: Record<string, unknown> } }
    expect(body.catalogue.providers).toEqual({
      maison: { base_url: "http://10.0.0.5:8080/v1", connect_timeout_ms: 5000, request_timeout_ms: 600000, enabled: true },
    })
    // No key was typed, so none is stored.
    expect(calls.some((c) => c.path.endsWith("/key"))).toBe(false)
  })

  it("asks for the owner's consent when the engine refuses to send a usable key to a new address, and stores nothing before it", async () => {
    const { calls } = await start({ consent: true })
    await preset(/OmniRoute/)
    typeKey("sk-test-123")
    fireEvent.click(button("Tester la connexion"))
    const box = await waitFor(() => { const b = document.querySelector<HTMLInputElement>("[data-confirm-redirect]"); expect(b).toBeTruthy(); return b! })
    expect(box.checked).toBe(false)
    expect(sent(calls)).toEqual(["POST /catalogue"])
    expect((post(calls, "/catalogue")[0].body as { confirm_redirect: boolean }).confirm_redirect).toBe(false)
    expect(screen.queryByText(/Connexion réussie/)).toBeNull()
    fireEvent.click(box)
    fireEvent.click(button("Tester la connexion"))
    await screen.findByText(/Connexion réussie/)
    expect(sent(calls)).toEqual(["POST /catalogue", "POST /catalogue", "POST /providers/omniroute/key", "POST /providers/omniroute/test"])
    expect((post(calls, "/catalogue")[1].body as { confirm_redirect: boolean }).confirm_redirect).toBe(true)
  })

  it("reports a settings change instead of overwriting, and writes nothing more", async () => {
    const host = await start()
    await preset(/OmniRoute/)
    host.home.revision = 9
    typeKey("sk-test-123")
    fireEvent.click(button("Tester la connexion"))
    await screen.findByText(/Les réglages ont changé/)
    expect(sent(host.calls)).toEqual(["POST /catalogue"])
  })

  it("signs the browser out when the session is gone", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ code: "unauthenticated" }), { status: 401, headers: { "content-type": "application/problem+json" } })))
    render(<FirstRun onSignedOut={signedOut} onDone={done} />)
    await waitFor(() => expect(signedOut).toHaveBeenCalled())
  })
})

describe("resuming the first-run flow", () => {
  it("opens on the model step when a connection with a key is already saved, and rewrites nothing to get there", async () => {
    const { calls } = await start({ home: { providers: [{ ...OMNIROUTE, credential: "stored" }] } })
    await screen.findByRole("heading", { name: "Choisissez un modèle" })
    await screen.findByRole("radiogroup", { name: "Modèle de conversation" })
    expect(sent(calls)).toEqual(["GET /providers/omniroute/models"])
  })

  it("opens on the first step when only the connection is saved, reuses it and stores the key", async () => {
    const { calls } = await start({ home: { providers: [OMNIROUTE] } })
    await screen.findByRole("heading", { name: "Connectez un fournisseur" })
    await preset(/OmniRoute/)
    typeKey("sk-test-123")
    fireEvent.click(button("Tester la connexion"))
    await screen.findByText(/Connexion réussie/)
    // The saved connection already is what the preset makes: it is neither rewritten nor given a second id.
    expect(sent(calls)).toEqual(["POST /providers/omniroute/key", "POST /providers/omniroute/test"])
  })

  it("does not declare a model twice: choosing the one already saved only assigns the roles", async () => {
    const { calls } = await start({ home: { providers: [{ ...OMNIROUTE, credential: "stored" }], models: [chatModel("omniroute", "combo/claude-sonnet-5-5")] } })
    await screen.findByRole("heading", { name: "Choisissez un modèle" })
    await pickSonnet()
    fireEvent.click(button("Continuer"))
    await screen.findByRole("heading", { name: "Parlez au Coordinateur" })
    expect(sent(calls)).toEqual(["GET /providers/omniroute/models", "POST /assignments"])
  })

  it("opens on the Coordinator step when everything is already in place", async () => {
    const { calls } = await start({ home: working })
    await screen.findByRole("heading", { name: "Parlez au Coordinateur" })
    expect(sent(calls)).toEqual([])
  })

  it("goes back to the first step without losing what was saved", async () => {
    await testedOmniroute()
    fireEvent.click(button("Continuer"))
    await screen.findByRole("heading", { name: "Choisissez un modèle" })
    fireEvent.click(button("Retour"))
    expect(screen.getByRole("heading", { name: "Connectez un fournisseur" })).toBeTruthy()
  })
})

describe("the first-run flow on a narrow screen", () => {
  it("keeps every control inside the page: steps wrap and lists scroll rather than widen it", async () => {
    // jsdom has no layout, so a 360 px width cannot be measured here: this pins the structure that keeps the page inside it.
    await testedOmniroute()
    const page = document.querySelector<HTMLElement>("[data-screen=first-run]")!
    expect(page.className).toContain("min-w-0")
    expect(within(page).getByRole("list", { name: "Étapes" }).className).toContain("flex-wrap")
    fireEvent.click(button("Continuer"))
    const list = await screen.findByRole("radiogroup", { name: "Modèle de conversation" })
    expect(list.className).toContain("overflow-auto")
  })
})
