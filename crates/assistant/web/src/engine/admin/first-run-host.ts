import { vi } from "vitest"

/**
 * A fake administration host for the first-run tests: it keeps the catalogue, the assignments and the credentials
 * the way the service does, refuses a stale revision, and records every request in order. Synthetic data only.
 */
export type Call = { method: string; path: string; body: Record<string, unknown> | null }
type Raw = Record<string, unknown>

export type Home = {
  revision: number
  providers: Raw[]
  models: Raw[]
  agents: Raw[]
  layers: Raw[]
  default_agent: string
  workflow_decision: string | null
}

export const PRESETS = [
  { id: "omniroute", label: "OmniRoute", protocol: "openai", api: "chat", base_url: "https://omniroute.example/v1", api_key_env: "OMNIROUTE_API_KEY", catalog_format: "omniroute", proxy: true },
  { id: "openai", label: "OpenAI", protocol: "openai", api: "chat", base_url: "https://api.openai.example/v1", api_key_env: "OPENAI_API_KEY", proxy: false },
  { id: "ollama", label: "Ollama", protocol: "openai", api: "chat", base_url: "http://localhost:11434/v1", proxy: false },
  { id: "custom", label: "Compatible OpenAI (personnalisé)", protocol: "openai", api: "chat", base_url: "", api_key_env: "CUSTOM_API_KEY", proxy: false },
]

export const ANNOUNCED = [
  { id: "combo/claude-sonnet-5-5", prefix: "combo", context_window: 200000, supports_tools: true, declared: false },
  { id: "combo/gpt-6.2-sol", prefix: "combo", supports_tools: true, declared: false },
  { id: "cc/claude-opus-5-5", prefix: "cc", context_window: 200000, supports_tools: true, declared: false },
  { id: "gpt-6.2-sol", prefix: "gpt", supports_tools: false, declared: false },
]

/** The provider entry the omniroute preset becomes, as the service reports it once saved without a key. */
export const OMNIROUTE = {
  id: "omniroute", label: "OmniRoute", base_url: "https://omniroute.example/v1", api_key_env: "OMNIROUTE_API_KEY", header_names: [],
  connect_timeout_ms: 5000, request_timeout_ms: 600000, catalog_format: "omniroute", proxy: true, enabled: true, credential: "missing", models: 0,
}

export const EMPTY: Home = { revision: 1, providers: [], models: [], agents: [], layers: [], default_agent: "assistant", workflow_decision: null }

export const chatModel = (provider: string, model: string, extra: Raw = {}): Raw => ({
  alias: `${provider}/${model}`, provider, model, api: "chat", supports_tools: true, variants: {}, enabled: true, provider_enabled: true, used_by: [], ...extra,
})

export type Options = {
  home?: Partial<Home>
  /** Refuse a catalogue write that names a new connection without the owner's consent to redirect a key. */
  consent?: boolean
  testOk?: boolean
  /** What another tab does to the home while the test runs. */
  duringTest?: (home: Home, keys: Record<string, string>) => void
  /** What another tab does right after a key was taken back. */
  afterClear?: (home: Home, keys: Record<string, string>) => void
  /** Refuse to store any key. */
  keyRefused?: boolean
  /** What a failed test answers besides `ok: false`. */
  testFailure?: Raw
  /** How many models a passed test counts. */
  testModels?: number
  /** Replies for routes the first-run flow does not use (the shell's own reads). */
  other?: (call: Call) => Response | undefined
  presets?: unknown
  announced?: unknown[]
}

export const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": status >= 400 ? "application/problem+json" : "application/json" } })

export function fakeHome(options: Options = {}) {
  const home: Home = { ...structuredClone(EMPTY), ...structuredClone(options.home ?? {}) } as Home
  const calls: Call[] = []
  const keys: Record<string, string> = {}
  const view = () => ({
    revision: home.revision,
    providers: home.providers.map((p) => ({ ...p, models: home.models.filter((m) => m.provider === p.id).length })),
    models: home.models, agents: home.agents, layers: home.layers, default_agent: home.default_agent,
    workflow_decision: home.workflow_decision, workflow_decision_default: "", import_problem: null, files_in_sync: true, gone_models: [],
  })
  const stale = (body: Raw) => (body.revision !== home.revision ? json(409, { code: "settings_changed", state: view() }) : null)

  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const call: Call = { method: init?.method ?? "GET", path: url.pathname, body: typeof init?.body === "string" ? JSON.parse(init.body) as Raw : null }
    calls.push(call)
    const body = call.body ?? {}
    const { path, method } = call
    if (method === "GET" && path === "/api/v1/admin") return json(200, view())
    if (method === "GET" && path === "/api/v1/admin/presets") return options.presets === "fail" ? json(500, { code: "boom" }) : json(200, options.presets ?? PRESETS)
    if (method === "POST" && path === "/api/v1/admin/catalogue") {
      const conflict = stale(body)
      if (conflict) return conflict
      const catalogue = body.catalogue as { providers: Record<string, Raw>; models: Raw[] }
      const before = new Set(home.providers.map((p) => p.id))
      const fresh = Object.keys(catalogue.providers).filter((id) => !before.has(id))
      if (options.consent && fresh.length > 0 && body.confirm_redirect !== true) {
        return json(422, { code: "redirect_unconfirmed", errors: [{ code: "redirect_unconfirmed", path: `/providers/${fresh[0]}/base_url`, message: "a usable key would be sent to a new address" }] })
      }
      home.providers = Object.entries(catalogue.providers).map(([id, p]) => ({
        header_names: [], connect_timeout_ms: 5000, request_timeout_ms: 600000, ...p, id,
        credential: home.providers.find((old) => old.id === id)?.credential ?? "missing", models: 0,
      }))
      home.models = catalogue.models.map((m) => ({ ...m, alias: `${m.provider}/${m.model}`, supports_tools: m.supports_tools === true, variants: m.variants ?? {}, provider_enabled: true, used_by: [] }))
      home.revision += 1
      return json(200, view())
    }
    if (method === "POST" && path === "/api/v1/admin/assignments") {
      const conflict = stale(body)
      if (conflict) return conflict
      const doc = body.assignments as { default_agent: string; workflow_decision?: string; agents: Record<string, Raw>; layers: Record<string, Raw> }
      home.default_agent = doc.default_agent
      home.agents = Object.entries(doc.agents).map(([role, a]) => ({ role, ...a }))
      home.layers = Object.entries(doc.layers).map(([role, a]) => ({ role, ...a }))
      home.workflow_decision = doc.workflow_decision ?? null
      home.revision += 1
      return json(200, view())
    }
    const key = path.match(/^\/api\/v1\/admin\/providers\/([^/]+)\/key$/)
    if (method === "POST" && key) {
      const provider = home.providers.find((p) => p.id === key[1])
      if (!provider) return json(404, { code: "unknown_provider" })
      if (options.keyRefused) return json(400, { code: "key_refused" })
      provider.credential = "stored"
      keys[key[1]] = String(body.api_key)
      return json(200, { credential: "stored", replaced: false })
    }
    const clear = path.match(/^\/api\/v1\/admin\/providers\/([^/]+)\/key\/clear$/)
    if (method === "POST" && clear) {
      const provider = home.providers.find((p) => p.id === clear[1])
      if (provider?.credential !== "stored") return json(404, { code: "not_found" })
      if (body.api_key !== undefined && body.api_key !== keys[clear[1]]) return json(409, { code: "key_changed" })
      provider.credential = "missing"
      delete keys[clear[1]]
      options.afterClear?.(home, keys)
      return new Response(null, { status: 204 })
    }
    const test = path.match(/^\/api\/v1\/admin\/providers\/([^/]+)\/test$/)
    if (method === "POST" && test) {
      options.duringTest?.(home, keys)
      return json(200, options.testOk === false
        ? { provider: test[1], ok: false, ...(options.testFailure ?? { status: 401, reason: "status", error: "english detail" }), elapsed_ms: 9 }
        : { provider: test[1], ok: true, status: 200, models: options.testModels ?? 4, elapsed_ms: 12 })
    }
    const models = path.match(/^\/api\/v1\/admin\/providers\/([^/]+)\/models$/)
    if (method === "GET" && models) {
      const announced = (options.announced ?? ANNOUNCED) as Raw[]
      return json(200, { provider: models[1], ok: true, status: 200, models: announced, fetched_at: "2026-12-21T09:00:00Z", new: announced.map((m) => m.id), gone: [] })
    }
    return options.other?.(call) ?? json(404, { code: "not_found" })
  }))
  return { calls, home, keys, view }
}
