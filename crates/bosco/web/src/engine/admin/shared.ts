import { plural } from "../../ui"
import { EngineError, reasonOf } from "../api"
import { CAPABILITIES } from "../admin-api"
import type {
  AdminAssignment, AdminConnectionTest, AdminState, AdminDiscoveredModel, AdminModel, AdminProvider, AssignmentsDocument, CapabilityKey, CapabilitySource, CapabilitySources, CatalogueDocument, ModelDraft,
  ProviderDraft,
} from "../admin-api"

/** The screens of the Administration sub-navigation, in the order the owner reads them. */
export type Screen = "providers" | "models" | "roles" | "secrets" | "settings" | "updates"

export const describe = (e: unknown) => reasonOf(e)

/** The address of a model's size of context in Administration › Modèles, for a refusal that asks for it. */
export const modelHref = (alias: string) => `#administration/modeles/${encodeURIComponent(alias)}`

/** A refusal as the owner reads it, plus the server's per-field problems so a screen can place them next to the field. */
export type Refusal = { text: string; fields: { path: string; message: string }[] }

/**
 * What a refused administration write means to the owner, by the problem's code. Field problems are returned
 * apart: a screen that shows one beside its input names the rest in the message, never the same one twice.
 */
export function explain(e: unknown, placed: ReadonlySet<string> = new Set()): Refusal {
  if (!(e instanceof EngineError)) return { text: `Enregistrement refusé : ${describe(e)}. Rien n’a été écrit.`, fields: [] }
  if (e.unknown) return { text: "Réponse perdue : on ne sait pas si l’enregistrement a abouti. Relisez l’état avant de réessayer ; rien n’a été renvoyé.", fields: [] }
  if (e.status === 409 && e.code === "settings_changed") return { text: "Les réglages ont changé depuis votre lecture : lisez-les à nouveau avant d’enregistrer. Rien n’a été écrit.", fields: [] }
  if (e.code === "redirect_unconfirmed") return { text: "Une clé utilisable (enregistrée ou dans une variable d’environnement) ou un en-tête enregistré serait envoyé à une nouvelle adresse ou par une nouvelle variable : cochez la confirmation avant d’enregistrer.", fields: [] }
  if ((e.status === 422 || e.status === 400) && e.fields.length > 0) {
    const rest = e.fields.filter((field) => !placed.has(field.path))
    const inPlace = e.fields.length - rest.length
    const details = rest.slice(0, 6).map((field) => `${field.path || "document"} : ${field.message}`).join(" · ")
    const placedNote = inPlace > 0 ? ` ${plural(inPlace, "champ est signalé", "champs sont signalés")} à sa place.` : ""
    return { text: `${details ? `Refusé — ${details}.` : "Refusé."}${placedNote} Rien n’a été écrit.`, fields: e.fields }
  }
  if (e.status === 503 && e.code === "admin_unavailable") return { text: "Ce foyer n’a pas d’environnement d’administration : ses fichiers ne peuvent pas être écrits depuis la page.", fields: [] }
  return { text: `Refusé (${describe(e)}). Rien n’a été écrit.`, fields: [] }
}

/** The connection a provider draft becomes in the document. */
export function providerOf(draft: ProviderDraft): CatalogueDocument["providers"][string] {
  return {
    label: draft.label?.trim() ? draft.label.trim() : undefined,
    base_url: draft.base_url.trim(),
    api_key_env: draft.api_key_env?.trim() ? draft.api_key_env.trim() : undefined,
    connect_timeout_ms: draft.connect_timeout_ms,
    request_timeout_ms: draft.request_timeout_ms,
    catalog_format: draft.catalog_format,
    // Written only when true: a direct connection carries no flag, as in the file the engine keeps.
    proxy: draft.proxy ? true : undefined,
    enabled: draft.enabled,
    // New values only. `{}` drops what is not named below; `undefined` with no name below keeps all.
    headers: draft.headers ?? (draft.keep_headers ? {} : undefined),
    // Stored values are asked for by name, even untouched ones: a renamed connection then gets a
    // refusal from the engine instead of losing them quietly.
    keep_headers: draft.keep_headers ?? (draft.header_names?.length ? draft.header_names : undefined),
  }
}

export function draftOf(provider: AdminProvider): ProviderDraft {
  return {
    id: provider.id, label: provider.label, base_url: provider.base_url, api_key_env: provider.api_key_env,
    connect_timeout_ms: provider.connect_timeout_ms, request_timeout_ms: provider.request_timeout_ms,
    catalog_format: provider.catalog_format === "omniroute" ? "omniroute" : undefined,
    proxy: provider.proxy ? true : undefined,
    enabled: provider.enabled, header_names: provider.header_names,
  }
}

/** What the owner reads next to a capability value. */
export const SOURCE_LABEL: Record<CapabilitySource, string> = {
  provider: "fournisseur", models_dev: "models.dev", owner: "saisi par vous", unknown: "inconnu",
}

/** Where one value of a draft comes from: no value is unknown, and a value nobody labelled was typed by the owner. */
export function sourceOf(model: ModelDraft, key: CapabilityKey): CapabilitySource {
  if (model[key] === undefined) return "unknown"
  const source = model.capability_sources?.[key]
  return source && source !== "unknown" ? source : "owner"
}

/** The draft of a value the owner set by hand: its source becomes the owner, and a cleared value leaves no source. */
export function withCapability<K extends CapabilityKey>(model: ModelDraft, key: K, value: ModelDraft[K]): ModelDraft {
  const sources = { ...model.capability_sources }
  if (value === undefined) delete sources[key]
  else sources[key] = "owner"
  return { ...model, [key]: value, capability_sources: Object.keys(sources).length ? sources : undefined }
}

export function modelDraftOf(model: AdminModel): ModelDraft {
  const known = model.capability_sources
  // `supports_tools` is a plain flag in the state, so only its source tells "cannot call tools" from "nobody knows".
  const toolsUnknown = known !== undefined && (known.supports_tools ?? "unknown") === "unknown"
  const sources: CapabilitySources = {}
  for (const key of CAPABILITIES) {
    const source = known?.[key]
    if (source && source !== "unknown" && !(key === "supports_tools" && toolsUnknown)) sources[key] = source
  }
  return {
    provider: model.provider, model: model.model, label: model.label,
    api: model.api === "fim" ? "fim" : model.api === "systemone" ? "systemone" : "chat",
    context_window: model.context_window, max_input_tokens: model.max_input_tokens,
    max_message_tokens: model.max_message_tokens, max_output_tokens: model.max_output_tokens,
    supports_tools: toolsUnknown ? undefined : model.supports_tools,
    capability_sources: Object.keys(sources).length ? sources : undefined,
    // Fields the form does not edit are carried through verbatim: a save never drops them.
    supports_parallel_tool_calls: model.supports_parallel_tool_calls, thinking: model.thinking,
    reasoning_history: model.reasoning_history,
    images: model.images, default_variant: model.default_variant, enabled: model.enabled,
    // The form does not edit a variant's body, so it is carried through untouched.
    variants: Object.keys(model.variants).length ? model.variants : undefined,
  }
}

/**
 * A model declared from what its provider announced, nothing more. A listing says "tools: no" for a model whose
 * entry simply carries no capability (proxies announce bare ids), so only a positive flag is taken: the rest stays
 * unknown rather than claiming the model cannot call tools. Each value taken is labelled as the provider's.
 */
export function declareDiscovered(provider: string, announced: AdminDiscoveredModel): ModelDraft {
  const draft: ModelDraft = { provider, model: announced.id, api: "chat", enabled: true }
  const sources: CapabilitySources = {}
  if (announced.context_window !== undefined) { draft.context_window = announced.context_window; sources.context_window = "provider" }
  if (announced.max_output_tokens !== undefined) { draft.max_output_tokens = announced.max_output_tokens; sources.max_output_tokens = "provider" }
  if (announced.supports_tools) { draft.supports_tools = true; sources.supports_tools = "provider" }
  if (Object.keys(sources).length) draft.capability_sources = sources
  return draft
}

export const providerName = (providers: ProviderDraft[], id: string) => {
  const provider = providers.find((entry) => entry.id.trim() === id.trim())
  return provider?.label?.trim() || id.trim() || "(sans connexion)"
}

/** The group an id belongs to, by the engine's rule: before the first `/`, else before the first `-`, else the whole id. */
export function prefixOf(id: string) {
  const slash = id.indexOf("/")
  if (slash > 0) return id.slice(0, slash)
  const dash = id.indexOf("-")
  return dash > 0 ? id.slice(0, dash) : id
}

/** A token count with plain spaces between thousands, the way the rest of the page writes numbers. */
export const thousands = (n: number) => String(n).replace(/\B(?=(\d{3})+(?!\d))/g, " ")

/** The engine refuses a catalogue declaring more models than this (`MAX_MODELS`, bosco-core admin). */
export const MAX_MODELS = 512

/** Why an addition of `adding` models is refused: the catalogue has a ceiling the engine enforces too. */
export const tooManyModels = (declared: number, adding: number) =>
  `Cet ajout dépasserait la limite de ${MAX_MODELS} modèles (${declared} déclarés, ${adding} sélectionnés) : désélectionnez-en ou retirez des modèles. Rien n’a été ajouté.`

/** Why a model cannot be turned off, removed or changed while a role, a persona or a workflow names it. */
export const usedBy = (alias: string, consumers: string[], what: string) =>
  `${alias} est utilisé par ${consumers.join(", ")} : réattribuez ces usages avant de ${what}.`

/** Why a model's API type cannot change: a role that calls it expects the type it was assigned with. */
export const usedAs = (api: string, consumers: string[]) =>
  `Utilisé comme ${API_LABEL[api as keyof typeof API_LABEL] ?? api} par ${consumers.join(", ")} : changez d’abord ces rôles.`

/** The alias a provider draft and upstream id make, so a form can offer what exists. */
export const aliasFor = (provider: string, model: string) => `${provider.trim()}/${model.trim()}`

/** A number of tokens as the owner types it (« 128 000 »); undefined for anything else. */
export function tokensTyped(text: string): number | undefined {
  const digits = text.replace(/\s/g, "")
  return /^[1-9]\d{0,9}$/.test(digits) ? Number(digits) : undefined
}

/** Where the size of a model's context is found: the words of the first run and of Modèles. */
export const CONTEXT_HELP = {
  what: "C’est tout ce que le modèle peut lire en une fois : la conversation, les outils et sa réponse.",
  where: "Service en ligne : la page du modèle la donne, souvent 128 000 ou plus. Serveur local : c’est celle avec laquelle vous l’avez lancé (OLLAMA_CONTEXT_LENGTH pour Ollama, --ctx-size pour llama.cpp).",
  doubt: "Dans le doute, mettez une taille plus petite, mais pas sous 16 000 : Bosco résumera seulement la conversation plus tôt.",
}

/** The smallest context Bosco's instructions and tools leave room in for a message (measured 2026-12-22). */
export const MIN_CONTEXT = 8192

/**
 * Why a connection's test failed, and what to do. `key`: whether the test sent one, and otherwise whether the form has a
 * field for it.
 */
export function testFailureFr({ reason, status }: Pick<AdminConnectionTest, "reason" | "status">, key: "sent" | "field" | "none"): string {
  if (reason === "no_key") return "Aucune clé n’est enregistrée pour ce fournisseur. Ajoutez-la, puis retestez."
  if (reason === "unusable") return "Cette connexion n’est pas utilisable. Vérifiez l’adresse."
  if (reason === "too_large") return "La liste de modèles de ce serveur est trop grande pour Bosco (plus de 16 Mo). L’adresse est bonne : réduisez cette liste sur le serveur, puis retestez."
  if (reason === "not_a_list") return "La réponse n’est pas une liste de modèles. Vérifiez l’adresse : elle finit souvent par /v1."
  if (status === 401 || status === 403) {
    return key === "sent" ? `Clé refusée (${status}). Vérifiez-la, sans espace autour, puis retestez.`
      : `Ce serveur demande une clé (${status}). ${key === "field" ? "Ajoutez-la, puis retestez." : "Choisissez « Compatible OpenAI (personnalisé) » pour en donner une."}`
  }
  if (status === 404) return "Aucune liste de modèles à cette adresse (404). Vérifiez-la : elle finit souvent par /v1."
  if (status !== undefined) return `Le serveur a répondu par une erreur (${status}). Réessayez plus tard.`
  return `${reason === "timeout" ? "Le serveur n’a pas répondu à temps" : "Serveur injoignable"}. Vérifiez l’adresse et que le serveur est lancé, puis retestez.`
}

/** One message per row the catalogue cannot be sent with, by row index. */
export type CatalogueProblems = { providers: Record<number, string>; models: Record<number, string> }

/**
 * What stops a catalogue from being sent. A row without an identifier or sharing one with another
 * row would otherwise be dropped or overwritten when the document is built, silently losing what the
 * owner typed; the screen names the row instead and sends nothing.
 */
export function catalogueProblems(providers: ProviderDraft[], models: ModelDraft[]): CatalogueProblems {
  const problems: CatalogueProblems = { providers: {}, models: {} }
  const providerIds = providers.map((provider) => provider.id.trim())
  providerIds.forEach((id, index) => {
    if (!id) problems.providers[index] = "Identifiant requis : une connexion sans identifiant ne peut pas être enregistrée."
    else if (providerIds.indexOf(id) !== index || providerIds.lastIndexOf(id) !== index) problems.providers[index] = "Identifiant déjà utilisé par une autre connexion."
  })
  const aliases = models.map((model) => aliasFor(model.provider, model.model))
  models.forEach((model, index) => {
    if (!model.provider.trim()) problems.models[index] = "Connexion requise."
    else if (!model.model.trim()) problems.models[index] = "Identifiant distant requis."
    else if (aliases.indexOf(aliases[index]) !== index || aliases.lastIndexOf(aliases[index]) !== index) problems.models[index] = `Alias déjà déclaré : ${aliases[index]}.`
  })
  return problems
}

export const hasProblems = (problems: CatalogueProblems) => Object.keys(problems.providers).length + Object.keys(problems.models).length > 0

/** The document the drafts become; call it only on drafts `catalogueProblems` accepted. */
export function catalogueOf(providers: ProviderDraft[], models: ModelDraft[]): CatalogueDocument {
  const catalogue: CatalogueDocument["providers"] = {}
  for (const draft of providers) catalogue[draft.id.trim()] = providerOf(draft)
  return {
    version: 1,
    providers: catalogue,
    models: models.map((model) => ({ ...model, provider: model.provider.trim(), model: model.model.trim() })),
  }
}

export function assignmentsOf(agents: AdminAssignment[], layers: AdminAssignment[], defaultAgent: string, workflowDecision: string): AssignmentsDocument {
  const document: AssignmentsDocument = { version: 1, default_agent: defaultAgent, agents: {}, layers: {} }
  // Omitted rather than empty: the engine then keeps the built-in decision model for new workflows.
  if (workflowDecision) document.workflow_decision = workflowDecision
  for (const agent of agents) document.agents[agent.role] = { model: agent.model, variant: agent.variant }
  for (const layer of layers) document.layers[layer.role] = { model: layer.model, variant: layer.variant }
  return document
}

/**
 * Whether saving `draft` could send a usable credential somewhere it was not sent: an existing
 * connection with a credential whose address or key variable changes, or a new connection naming a
 * variable that may be set. The engine refuses those saves without consent; the screen offers the
 * consent where the edit is.
 */
export function redirectsCredential(draft: ProviderDraft, saved: AdminProvider | undefined): boolean {
  if (!saved) return Boolean(draft.api_key_env?.trim())
  // A stored header can hold a secret too, and it follows the address.
  const keepsHeader = (draft.keep_headers ?? draft.header_names ?? []).length > 0
  // A stored name typed again may carry the same value, which the page cannot tell and the engine does.
  const stored = saved.header_names.map((name) => name.toLowerCase())
  const retypes = Object.keys(draft.headers ?? {}).some((name) => stored.includes(name.toLowerCase()))
  if ((keepsHeader || retypes) && draft.base_url.trim() !== saved.base_url) return true
  if (saved.credential === "missing") return false
  return draft.base_url.trim() !== saved.base_url || (draft.api_key_env?.trim() || undefined) !== (saved.api_key_env || undefined)
}

export const CREDENTIAL: Record<string, { label: string; tone: "ok" | "warn" | "bad" }> = {
  stored: { label: "Clé enregistrée", tone: "ok" },
  environment: { label: "Variable d’environnement", tone: "warn" },
  missing: { label: "Clé manquante", tone: "bad" },
}

const ROLE_FR: Record<string, string> = {
  bosco: "Bosco (défaut)",
  reflex: "Réflexe (complétion)",
  instinct: "Décision",
  metacognition: "Réflexion d’arrière-plan",
}

/**
 * A role as the owner reads it. The same layer is named the same way wherever it appears, so a
 * dependency list and the assignment form never call one thing by two names.
 */
export const roleLabel = (role: string) => {
  if (ROLE_FR[role]) return ROLE_FR[role]
  // The engine reports the workflow decision model under this bare name in a model's `used_by`.
  if (role === "workflow_decision") return "Décision des workflows"
  if (role.startsWith("persona ")) return `Persona ${role.slice("persona ".length)}`
  if (role.startsWith("layers.")) {
    const name = role.slice("layers.".length)
    return ROLE_FR[name] ? `couche ${ROLE_FR[name]}` : `couche ${name}`
  }
  if (role.startsWith("agents.")) {
    const name = role.slice("agents.".length)
    return ROLE_FR[name] ? `rôle ${ROLE_FR[name]}` : `rôle ${name}`
  }
  if (role.startsWith("workflow ")) return `Workflow ${role.slice("workflow ".length)}`
  return role
}

/** The wire API each layer requires, as the engine checks it. */
export const LAYER_APIS: Record<string, string> = { reflex: "fim", instinct: "systemone", metacognition: "chat" }

export const API_LABEL: Record<ModelDraft["api"], string> = { chat: "Chat", fim: "Complétion FIM", systemone: "Décision" }

/** The kind of consumer a `used_by` entry names, with the name to link to. */
export type Consumer = { kind: "persona" | "workflow" | "role"; name: string; label: string }

export function consumerOf(entry: string): Consumer {
  if (entry.startsWith("persona ")) return { kind: "persona", name: entry.slice("persona ".length), label: entry.slice("persona ".length) }
  if (entry.startsWith("workflow ")) return { kind: "workflow", name: entry.slice("workflow ".length), label: entry.slice("workflow ".length) }
  return { kind: "role", name: entry, label: roleLabel(entry) }
}

/**
 * Why a model a role names cannot serve a call: absent from the catalogue, or switched off, alone or with its
 * connection. `null` when it can. The same words are used on the Rôles screen and in the navigation badge.
 */
export function modelProblem(models: AdminModel[], alias: string): string | null {
  const model = models.find((entry) => entry.alias === alias)
  if (!model) return "Modèle absent du catalogue"
  if (!model.enabled) return "Modèle désactivé"
  if (!model.provider_enabled) return "Fournisseur désactivé"
  return null
}

/**
 * A connection a conversation can reach: switched on, and either holding a credential or naming no key variable at
 * all. A keyless local server has no credential to show, so its absence only counts against a connection that
 * says it needs one.
 */
export const reachable = (provider: AdminProvider) => provider.enabled && !lacksKey(provider)

/** A connection that says it needs a key and has none; one that names no key variable needs none. */
export const lacksKey = (provider: AdminProvider) => provider.credential === "missing" && Boolean(provider.api_key_env)

/** Whether a call to `alias` can be served as a chat turn: declared, a chat model, switched on, on a reachable connection. */
export function servesChat(state: AdminState, alias: string): boolean {
  const model = state.models.find((entry) => entry.alias === alias)
  const provider = model && state.providers.find((entry) => entry.id === model.provider)
  return model !== undefined && model.api === "chat" && model.enabled && model.provider_enabled && provider !== undefined && reachable(provider)
}

/**
 * Whether the home still lacks what a first conversation needs: a usable chat model on the default role. Nothing else
 * is asked: the decision layer, the other roles and the other connections are never a condition.
 */
export function needsFirstRun(state: AdminState): boolean {
  const role = state.agents.find((agent) => agent.role === state.default_agent)
  return !role || !servesChat(state, role.model)
}
