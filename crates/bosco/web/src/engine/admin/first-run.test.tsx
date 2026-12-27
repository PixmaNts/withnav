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
    expect(saved.models).toEqual([{ provider: "omniroute", model: "combo/claude-sonnet-5-5", api: "chat", enabled: true, context_window: 200000, supports_tools: true, capability_sources: { context_window: "provider", supports_tools: "provider" } }])
    expect(post(calls, "/assignments")[0].body).toEqual({
      revision: 3,
      assignments: { version: 1, default_agent: "assistant", agents: { assistant: { model: SONNET }, coordinator: { model: SONNET } }, layers: {} },
    })
  })

  it("asks for the size of the context when the provider does not state it, and only then", async () => {
    const { calls } = await start({ home: { providers: [{ ...OMNIROUTE, credential: "stored" }] } })
    await pickSonnet()
    expect(screen.queryByLabelText(/Taille du contexte/)).toBeNull()
    fireEvent.click(screen.getByRole("button", { name: /^gpt/ }))
    fireEvent.click(await screen.findByRole("radio", { name: /^gpt-6.2-sol/ }))
    const field = screen.getByLabelText("Taille du contexte de gpt-6.2-sol, en jetons")
    const described = () => field.getAttribute("aria-describedby")!.split(" ").map((id) => document.getElementById(id)!.textContent).join(" ")
    const help = described()
    for (const words of ["Ce fournisseur ne la donne pas", "la page du modèle la donne", "--ctx-size pour llama.cpp", "Dans le doute"]) expect(help).toContain(words)
    expect(button("Continuer").disabled).toBe(true)
    expect(screen.getByText("Indiquez la taille du contexte.")).toBeTruthy()
    for (const wrong of ["beaucoup", "0", "128,5"]) {
      fireEvent.change(field, { target: { value: wrong } })
      expect(button("Continuer").disabled).toBe(true)
      expect(screen.getByText("La taille est un nombre entier, par exemple 128 000.", { normalizer: (text) => text })).toBeTruthy()
    }
    // What a server such as Ollama starts with can be under what the Coordinator needs to answer at all.
    fireEvent.change(field, { target: { value: "4096" } })
    expect(button("Continuer").disabled).toBe(true)
    expect(described()).toContain("Trop petit pour le Coordinateur")
    fireEvent.change(field, { target: { value: "128 000" } })
    fireEvent.click(button("Continuer"))
    await screen.findByRole("heading", { name: "Parlez au Coordinateur" })
    const saved = (post(calls, "/catalogue")[0].body as { catalogue: { models: unknown[] } }).catalogue.models
    expect(saved).toEqual([{ provider: "omniroute", model: "gpt-6.2-sol", api: "chat", enabled: true, context_window: 128000, capability_sources: { context_window: "owner" } }])
  })

  it("offers the size a proxy states, for the owner to confirm or lower", async () => {
    const { calls } = await start({ home: { providers: [{ ...OMNIROUTE, credential: "stored" }] },
      announced: [{ id: "combo/un", prefix: "combo", proxy_context_window: 1000000, supports_tools: false, declared: false }, { id: "combo/deux", prefix: "combo", supports_tools: false, declared: false }] })
    fireEvent.click(await screen.findByRole("radio", { name: /combo\/un.*contexte 1\s000\s000 selon le proxy/ }))
    const field = () => screen.getByLabelText(/^Taille du contexte de/) as HTMLInputElement
    expect(field().value).toMatch(/^1\s000\s000$/)
    expect(screen.getByText(/^Votre proxy annonce 1\s000\s000 jetons\./)).toBeTruthy()
    // Lowered by the owner, the size is his: the sentence still says what the proxy stated.
    fireEvent.change(field(), { target: { value: "128000" } })
    expect(screen.getByText(/^Votre proxy annonce 1\s000\s000 jetons\./)).toBeTruthy()
    expect(screen.queryByText(/Ce fournisseur ne la donne pas/)).toBeNull()
    expect(button("Continuer").disabled).toBe(false)
    fireEvent.click(screen.getByRole("radio", { name: /combo\/deux/ }))
    expect(field().value).toBe("")
    expect(screen.getByText(/^Ce fournisseur ne la donne pas/)).toBeTruthy()
    fireEvent.click(screen.getByRole("radio", { name: /combo\/un/ }))
    fireEvent.click(button("Continuer"))
    await screen.findByRole("heading", { name: "Parlez au Coordinateur" })
    const saved = (post(calls, "/catalogue")[0].body as { catalogue: { models: unknown[] } }).catalogue.models
    expect(saved).toEqual([{ provider: "omniroute", model: "combo/un", api: "chat", enabled: true, context_window: 1000000, capability_sources: { context_window: "owner" } }])
  })

  it("asks for the size of a model already declared without one, and keeps what the declaration held", async () => {
    const { calls } = await start({ home: { providers: [{ ...OMNIROUTE, credential: "stored" }], models: [chatModel("omniroute", "gpt-6.2-sol", { label: "Le mien" }), chatModel("omniroute", "other")] } })
    fireEvent.click(await screen.findByRole("button", { name: /^gpt/ }))
    fireEvent.click(await screen.findByRole("radio", { name: /^gpt-6.2-sol/ }))
    fireEvent.change(screen.getByLabelText(/^Taille du contexte de/), { target: { value: "32000" } })
    fireEvent.click(button("Continuer"))
    await screen.findByRole("heading", { name: "Parlez au Coordinateur" })
    const saved = (post(calls, "/catalogue")[0].body as { catalogue: { models: Record<string, unknown>[] } }).catalogue.models
    expect(saved.map((model) => [model.model, model.label, model.context_window])).toEqual([["gpt-6.2-sol", "Le mien", 32000], ["other", undefined, undefined]])
  })

  it.each([4096, 8191])("refuses an announced context of %i", async (context_window) => {
    const { calls } = await start({ home: { providers: [{ ...OMNIROUTE, credential: "stored" }] },
      announced: [{ id: "combo/claude-sonnet-5-5", prefix: "combo", context_window, supports_tools: true, declared: false }] })
    await pickSonnet()
    expect(button("Continuer").disabled).toBe(true)
    expect(screen.getByText(/^Trop petit pour le Coordinateur : ce serveur annonce .* relancez votre serveur avec un contexte plus grand\.$/)).toBeTruthy()
    expect(post(calls, "/assignments")).toHaveLength(0)
  })

  it("refuses a context declared too small, says where to correct it, and takes the smallest one that works", async () => {
    const { home } = await start({ home: { providers: [{ ...OMNIROUTE, credential: "stored" }],
      models: [chatModel("omniroute", "combo/claude-sonnet-5-5", { context_window: 4096 }), chatModel("omniroute", "combo/gpt-6.2-sol", { context_window: 8192 })] } })
    await pickSonnet()
    expect(button("Continuer").disabled).toBe(true)
    expect(screen.getByText(/^Trop petit pour le Coordinateur : ce modèle est déclaré avec .* corrigez sa taille dans Administration › Modèles\.$/)).toBeTruthy()
    fireEvent.click(screen.getByRole("radio", { name: /combo\/gpt-6.2-sol/ }))
    fireEvent.click(button("Continuer"))
    await screen.findByRole("heading", { name: "Parlez au Coordinateur" })
    expect(home.agents[0]).toMatchObject({ model: "omniroute/combo/gpt-6.2-sol" })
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
    expect(result.textContent).toBe("Clé refusée (401). Vérifiez-la, sans espace autour, puis retestez.")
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

  it.each([
    [{ reason: "unreachable" }, "Serveur injoignable. Vérifiez l’adresse et que le serveur est lancé, puis retestez."],
    [{ reason: "timeout" }, "Le serveur n’a pas répondu à temps. Vérifiez l’adresse et que le serveur est lancé, puis retestez."],
    [{ reason: "status", status: 401 }, "Ce serveur demande une clé (401). Choisissez « Compatible OpenAI (personnalisé) » pour en donner une."],
    [{ reason: "status", status: 404 }, "Aucune liste de modèles à cette adresse (404). Vérifiez-la : elle finit souvent par /v1."],
    [{ reason: "status", status: 500 }, "Le serveur a répondu par une erreur (500). Réessayez plus tard."],
    [{ reason: "too_large" }, "La liste de modèles de ce serveur est trop grande pour Bosco (plus de 16 Mo). L’adresse est bonne : réduisez cette liste sur le serveur, puis retestez."],
    [{ reason: "not_a_list" }, "La réponse n’est pas une liste de modèles. Vérifiez l’adresse : elle finit souvent par /v1."],
    [{ reason: "unusable" }, "Cette connexion n’est pas utilisable. Vérifiez l’adresse."],
  ])("says in French why a server without a key failed its test: %o", async (testFailure, words) => {
    await start({ testOk: false, testFailure: { ...testFailure, error: "english detail" } })
    await preset(/Ollama/)
    fireEvent.click(button("Tester la connexion"))
    await waitFor(() => expect(document.querySelector("[role=status][data-tone=bad]")?.textContent).toBe(words))
  })

  it("saves nothing of a connection whose test failed, and keeps what was typed for the next try", async () => {
    const host = await start({ testOk: false })
    await preset(/OmniRoute/)
    typeKey("sk-wrong")
    fireEvent.click(button("Tester la connexion"))
    await screen.findByText(/Clé refusée/)
    expect(host.home.providers).toEqual([])
    expect(sent(host.calls)).toEqual(["POST /catalogue", "POST /providers/omniroute/key", "POST /providers/omniroute/test", "POST /providers/omniroute/key/clear", "POST /catalogue"])
    expect((screen.getByLabelText(/^Clé/) as HTMLInputElement).value).toBe("sk-wrong")
    expect(button("Tester la connexion").disabled).toBe(false)
  })

  it("saves nothing either when the key is refused before the test", async () => {
    const host = await start({ keyRefused: true })
    await preset(/OmniRoute/)
    typeKey("mauvaise clé")
    fireEvent.click(button("Tester la connexion"))
    expect(await screen.findByRole("alert")).toBeTruthy()
    await waitFor(() => expect(host.home.providers).toEqual([]))
    expect(host.calls.some((c) => c.path.endsWith("/test"))).toBe(false)
  })

  it.each<[string, NonNullable<Options["duringTest"]>, { address?: string; models?: number }]>([
    ["changed its address", (home) => { home.providers[0].base_url = "https://autre.example/v1"; home.revision += 1 }, { address: "https://autre.example/v1" }],
    ["replaced its key", (_, keys) => { keys.omniroute = "sk-autre" }, {}],
    ["declared a model on it", (home) => { home.models.push(chatModel("omniroute", "m")); home.revision += 1 }, { models: 1 }],
  ])("leaves a connection alone when another tab %s during its failed test", async (_, duringTest, { address = "https://omniroute.example/v1", models = 0 }) => {
    const host = await start({ testOk: false, duringTest })
    await preset(/OmniRoute/)
    typeKey("sk-wrong")
    fireEvent.click(button("Tester la connexion"))
    await screen.findByText(/Clé refusée/)
    await waitFor(() => expect(button("Tester la connexion").disabled).toBe(false))
    expect(host.home.providers).toMatchObject([{ id: "omniroute", base_url: address, credential: "stored" }])
    expect(host.home.models).toHaveLength(models)
    expect(post(host.calls, "/catalogue")).toHaveLength(1)
  })

  it.each<[string, NonNullable<Options["afterClear"]>, string[], string | undefined]>([
    ["edits the connection", () => {}, ["omniroute"], "sk-wrong"],
    ["edits the connection and stores its own key", (home, keys) => { home.providers[0].credential = "stored"; keys.omniroute = "sk-autre" }, ["omniroute"], "sk-autre"],
    ["deletes the connection", (home) => { home.providers = [] }, [], undefined],
  ])("gives the key back when another tab %s between the key and the connection taken back", async (_, edit, left, held) => {
    const host = await start({ testOk: false, afterClear: (home, keys) => { home.providers[0].base_url = "https://autre.example/v1"; edit(home, keys); home.revision += 1 } })
    await preset(/OmniRoute/)
    typeKey("sk-wrong")
    fireEvent.click(button("Tester la connexion"))
    await screen.findByText(/Clé refusée/)
    await waitFor(() => expect(button("Tester la connexion").disabled).toBe(false))
    expect(host.home.providers).toMatchObject(left.map((id) => ({ id, base_url: "https://autre.example/v1", credential: "stored" })))
    expect(host.keys.omniroute).toBe(held)
    expect(screen.queryByRole("alert")).toBeNull()
    expect(host.calls.at(-1)).toMatchObject({ method: "GET", path: "/api/v1/admin" })
  })

  it("leaves a connection without a key when another tab gives it one during its failed test", async () => {
    const host = await start({ testOk: false, duringTest: (home) => { home.providers[0].credential = "stored" } })
    await preset(/Ollama/)
    fireEvent.click(button("Tester la connexion"))
    await waitFor(() => expect(post(host.calls, "/providers/ollama/test")).toHaveLength(1))
    await waitFor(() => expect(button("Tester la connexion").disabled).toBe(false))
    expect(host.home.providers).toMatchObject([{ id: "ollama", credential: "stored" }])
  })

  it("leaves a connection saved before as it is when its test fails", async () => {
    const host = await start({ testOk: false, home: { providers: [OMNIROUTE] } })
    await preset(/OmniRoute/)
    typeKey("sk-wrong")
    fireEvent.click(button("Tester la connexion"))
    await screen.findByText(/Clé refusée/)
    expect(host.home.providers.map((provider) => provider.id)).toEqual(["omniroute"])
  })

  it("counts one model in the singular", async () => {
    await start({ testModels: 1, announced: [{ id: "seul", prefix: "seul", supports_tools: true, declared: false }] })
    await preset(/Ollama/)
    fireEvent.click(button("Tester la connexion"))
    expect((await screen.findByText(/Connexion réussie/)).textContent).toContain("· 1 modèle trouvé ·")
    fireEvent.click(button("Continuer"))
    expect(await screen.findByPlaceholderText("Chercher parmi 1 modèle")).toBeTruthy()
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
    const { calls } = await start({ home: { providers: [{ ...OMNIROUTE, credential: "stored" }], models: [chatModel("omniroute", "combo/claude-sonnet-5-5", { context_window: 200000 })] } })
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
