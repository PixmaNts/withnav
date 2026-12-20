import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { ArrowClockwiseIcon, CheckIcon, CopySimpleIcon, KeyIcon, PlugsConnectedIcon, PlusIcon, TrashIcon, WarningCircleIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { Callout, Facts, H1, H2, Loading, Pill, StatusLine, plural } from "../ui"
import type { Note } from "../store"
import { EngineError } from "./api"
import {
  clearAdminKey, deleteAdminSecret, discoverModels, getAdmin, getAdminSettings, listAdminSecrets, modelUsage, storeAdminKey, storeAdminSecret,
  testConnection, writeAdminSettings, writeAssignments, writeCatalogue,
  type AdminAssignment, type AdminAutoTaskSettings, type AdminConnectionTest, type AdminDiscoveredModel, type AdminDiscovery, type AdminModel, type AdminModelUsage, type AdminProvider, type AdminSecretItem, type AdminSettingsState, type AdminState, type AdminTelegramSettings, type AssignmentsDocument, type CatalogueDocument, type ModelDraft, type ProviderDraft,
} from "./admin-api"

/**
 * Administration: the owner adds a provider, stores its key, declares or imports its models, assigns them to the
 * assistant's roles and tests each connection — from this page, without editing a file or restarting the service.
 *
 * The page never sees a key twice: a connection reports where its credential comes from, and a key is sent once when
 * it is entered. Every document write names the revision the page read, so two screens cannot silently overwrite each
 * other: the second one is told the settings moved and shows what it now holds.
 */

type Load = { status: "loading" } | { status: "ready"; state: AdminState } | { status: "error"; error: string }

const describe = (e: unknown) => (e instanceof EngineError ? (e.code ?? e.message) : String(e))

/** What a refused administration write means to the owner, by the problem's code. */
function refusal(e: unknown): string {
  if (!(e instanceof EngineError)) return `Enregistrement refusé : ${describe(e)}. Rien n’a été écrit.`
  if (e.unknown) return "Réponse perdue : on ne sait pas si l’enregistrement a abouti. Relisez l’état avant de réessayer ; rien n’a été renvoyé."
  if (e.status === 409 && e.code === "settings_changed") return "Les réglages ont changé depuis votre lecture : lisez-les à nouveau avant d’enregistrer. Rien n’a été écrit."
  if (e.code === "redirect_unconfirmed") return "Une clé utilisable (enregistrée ou dans une variable d’environnement) serait envoyée à une adresse ou par une variable qu’elle ne servait pas : cochez la confirmation avant d’enregistrer."
  if (e.code === "import_unconfirmed") return "Les fichiers existants du service n’ont pas pu être importés et cet enregistrement les remplacerait : cochez la confirmation de remplacement des fichiers avant d’enregistrer."
  if ((e.status === 422 || e.status === 400) && e.fields.length > 0) {
    const details = e.fields.slice(0, 6).map((field) => `${field.path || "document"} : ${field.message}`).join(" · ")
    return `Refusé${details ? ` — ${details}` : ""}. Rien n’a été écrit.`
  }
  if (e.status === 503 && e.code === "admin_unavailable") return "Ce foyer n’a pas d’environnement d’administration : ses fichiers ne peuvent pas être écrits depuis la page."
  return `Refusé (${describe(e)}). Rien n’a été écrit.`
}

/** The connection a provider draft becomes in the document. */
function providerOf(draft: ProviderDraft): CatalogueDocument["providers"][string] {
  return {
    label: draft.label?.trim() ? draft.label.trim() : undefined,
    base_url: draft.base_url.trim(),
    api_key_env: draft.api_key_env?.trim() ? draft.api_key_env.trim() : undefined,
    connect_timeout_ms: draft.connect_timeout_ms,
    request_timeout_ms: draft.request_timeout_ms,
    catalog_format: draft.catalog_format,
    enabled: draft.enabled,
    // Omitted unless the form actually holds values: the engine then keeps the stored ones.
    headers: draft.headers && Object.keys(draft.headers).length > 0 ? draft.headers : undefined,
  }
}

function draftOf(provider: AdminProvider): ProviderDraft {
  return {
    id: provider.id, label: provider.label, base_url: provider.base_url, api_key_env: provider.api_key_env,
    connect_timeout_ms: provider.connect_timeout_ms, request_timeout_ms: provider.request_timeout_ms,
    catalog_format: provider.catalog_format === "omniroute" ? "omniroute" : undefined,
    enabled: provider.enabled, header_names: provider.header_names,
  }
}

function modelDraftOf(model: AdminModel): ModelDraft {
  return {
    provider: model.provider, model: model.model, label: model.label,
    api: model.api === "fim" ? "fim" : model.api === "systemone" ? "systemone" : "chat",
    context_window: model.context_window, max_input_tokens: model.max_input_tokens,
    max_message_tokens: model.max_message_tokens, max_output_tokens: model.max_output_tokens,
    supports_tools: model.supports_tools,
    // Fields the form does not edit are carried through verbatim: a save never drops them.
    supports_parallel_tool_calls: model.supports_parallel_tool_calls, thinking: model.thinking,
    reasoning_history: model.reasoning_history,
    images: model.images, default_variant: model.default_variant, enabled: model.enabled,
    // The form does not edit a variant's body, so it is carried through untouched.
    variants: Object.keys(model.variants).length ? model.variants : undefined,
  }
}

/** The engine refuses a catalogue declaring more models than this (`MAX_MODELS`, assistant-core admin). */
const MAX_MODELS = 512

/** One message per row the catalogue cannot be sent with, by row index. */
type CatalogueProblems = { providers: Record<number, string>; models: Record<number, string> }

/**
 * What stops a catalogue from being sent. A row without an identifier or sharing one with another
 * row would otherwise be dropped or overwritten when the document is built, silently losing what the
 * owner typed; the screen names the row instead and sends nothing.
 */
function catalogueProblems(providers: ProviderDraft[], models: ModelDraft[]): CatalogueProblems {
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

const hasProblems = (problems: CatalogueProblems) => Object.keys(problems.providers).length + Object.keys(problems.models).length > 0

/** The document the drafts become; call it only on drafts `catalogueProblems` accepted. */
function catalogueOf(providers: ProviderDraft[], models: ModelDraft[]): CatalogueDocument {
  const catalogue: CatalogueDocument["providers"] = {}
  for (const draft of providers) catalogue[draft.id.trim()] = providerOf(draft)
  return {
    version: 1,
    providers: catalogue,
    models: models.map((model) => ({ ...model, provider: model.provider.trim(), model: model.model.trim() })),
  }
}

function assignmentsOf(agents: AdminAssignment[], layers: AdminAssignment[], defaultAgent: string, workflowDecision: string): AssignmentsDocument {
  const document: AssignmentsDocument = { version: 1, default_agent: defaultAgent, agents: {}, layers: {} }
  // Omitted rather than empty: the engine then keeps the built-in decision model for new workflows.
  if (workflowDecision) document.workflow_decision = workflowDecision
  for (const agent of agents) document.agents[agent.role] = { model: agent.model, variant: agent.variant }
  for (const layer of layers) document.layers[layer.role] = { model: layer.model, variant: layer.variant }
  return document
}

const CREDENTIAL: Record<string, { label: string; tone: "ok" | "warn" | "bad" }> = {
  stored: { label: "clé enregistrée", tone: "ok" },
  environment: { label: "variable d’environnement", tone: "warn" },
  missing: { label: "aucune clé", tone: "bad" },
}

const ROLE_FR: Record<string, string> = {
  assistant: "Assistant (défaut)",
  coordinator: "Coordinateur",
  reflex: "Réflexe (complétion)",
  instinct: "Décision",
  metacognition: "Réflexion d’arrière-plan",
}

/**
 * A role as the owner reads it. The same layer is named the same way wherever it appears, so a
 * dependency list and the assignment form never call one thing by two names.
 */
const roleLabel = (role: string) => {
  if (ROLE_FR[role]) return ROLE_FR[role]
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

export function Admin({ onSignedOut }: { onSignedOut: () => void }) {
  const [load, setLoad] = useState<Load>({ status: "loading" })
  const [note, setNote] = useState<Note | null>(null)
  const [tab, setTab] = useState("providers")
  const [providers, setProviders] = useState<ProviderDraft[]>([])
  const [models, setModels] = useState<ModelDraft[]>([])
  const [agents, setAgents] = useState<AdminAssignment[]>([])
  const [layers, setLayers] = useState<AdminAssignment[]>([])
  const [defaultAgent, setDefaultAgent] = useState("assistant")
  const [workflowDecision, setWorkflowDecision] = useState("")
  const [busy, setBusy] = useState(false)
  // The owner's explicit consent to move a stored key to another address: shown by the card that
  // needs it, sent with the save, and cleared whenever the catalogue draft is read again.
  const [redirectConfirmed, setRedirectConfirmed] = useState(false)
  // The same kind of consent to replace files the first import could not read.
  const [importConfirmed, setImportConfirmed] = useState(false)
  // Row problems stay hidden until a save was refused, so a freshly added empty row is not shouted at.
  const [showProblems, setShowProblems] = useState(false)
  // The catalogue and the assignments are two documents with two drafts. A draft is dirty once the
  // owner edited it; saving one document (or storing a key) must never throw the other one's edits
  // away, so a read only replaces a draft that is not dirty or that was just saved.
  const catalogueDirty = useRef(false)
  const assignmentsDirty = useRef(false)

  const adopt = useCallback((state: AdminState, saved: "all" | "catalogue" | "assignments" | "none" = "all") => {
    setLoad({ status: "ready", state })
    if (saved === "all" || saved === "catalogue" || !catalogueDirty.current) {
      catalogueDirty.current = false
      setProviders(state.providers.map(draftOf))
      setModels(state.models.map(modelDraftOf))
      setRedirectConfirmed(false)
      setImportConfirmed(false)
      setShowProblems(false)
    }
    if (saved === "all" || saved === "assignments" || !assignmentsDirty.current) {
      assignmentsDirty.current = false
      setAgents(state.agents)
      setLayers(state.layers)
      setDefaultAgent(state.default_agent)
      setWorkflowDecision(state.workflow_decision ?? "")
    }
  }, [])

  const editProviders = useCallback((next: ProviderDraft[]) => { catalogueDirty.current = true; setProviders(next) }, [])
  const editModels = useCallback((next: ModelDraft[]) => { catalogueDirty.current = true; setModels(next) }, [])
  const editAgents = useCallback((next: AdminAssignment[]) => { assignmentsDirty.current = true; setAgents(next) }, [])
  const editLayers = useCallback((next: AdminAssignment[]) => { assignmentsDirty.current = true; setLayers(next) }, [])
  const editDefaultAgent = useCallback((next: string) => { assignmentsDirty.current = true; setDefaultAgent(next) }, [])
  const editWorkflowDecision = useCallback((next: string) => { assignmentsDirty.current = true; setWorkflowDecision(next) }, [])
  // A key was stored or forgotten: only the credentials of the state moved.
  const adoptCredentials = useCallback((state: AdminState) => adopt(state, "none"), [adopt])

  // `stale` names the document whose save lost its revision: only that draft is reset to what the
  // server now holds; the other keeps its unsaved edits, as after a successful save.
  const read = useCallback(async (stale: "all" | "catalogue" | "assignments" = "all") => {
    setLoad({ status: "loading" })
    try {
      adopt(await getAdmin(), stale)
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      setLoad({ status: "error", error: describe(error) })
    }
  }, [adopt, onSignedOut])

  useEffect(() => {
    void read()
  }, [read])

  const state = load.status === "ready" ? load.state : null

  const saveCatalogue = async () => {
    if (!state) return
    const problems = catalogueProblems(providers, models)
    if (hasProblems(problems)) {
      setShowProblems(true)
      const count = Object.keys(problems.providers).length + Object.keys(problems.models).length
      setNote({ tone: "bad", text: `${plural(count, "ligne est à corriger", "lignes sont à corriger")} avant l’enregistrement (fournisseurs ou modèles). Rien n’a été envoyé.` })
      return
    }
    setBusy(true)
    setNote(null)
    try {
      const next = await writeCatalogue(state.revision, catalogueOf(providers, models), redirectConfirmed, importConfirmed)
      adopt(next, "catalogue")
      setNote({ tone: "ok", text: "Enregistré : les fichiers du service sont à jour, la prochaine session et le prochain run en tiennent compte." })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      if (error instanceof EngineError && error.status === 409 && error.code === "settings_changed") {
        await read("catalogue")
      }
      setNote({ tone: "bad", text: refusal(error) })
    } finally {
      setBusy(false)
    }
  }

  const saveAssignments = async () => {
    if (!state) return
    setBusy(true)
    setNote(null)
    try {
      const next = await writeAssignments(state.revision, assignmentsOf(agents, layers, defaultAgent, workflowDecision))
      adopt(next, "assignments")
      setNote({ tone: "ok", text: "Affectations enregistrées : les prochaines conversations et les prochains runs les utilisent." })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      if (error instanceof EngineError && error.status === 409 && error.code === "settings_changed") {
        await read("assignments")
      }
      setNote({ tone: "bad", text: refusal(error) })
    } finally {
      setBusy(false)
    }
  }

  if (load.status === "loading") return <div className="p-6"><Loading label="Administration" /></div>
  if (load.status === "error") {
    return (
      <div className="p-6">
        <H1>Administration</H1>
        <Callout tone="bad" title="Lecture impossible">{load.error}</Callout>
        <Button size="sm" variant="outline" onClick={() => void read()}><ArrowClockwiseIcon aria-hidden />Réessayer</Button>
      </div>
    )
  }
  if (!state) return null

  const aliases = state.models.filter((model) => model.enabled && model.provider_enabled).map((model) => model.alias)
  // Each layer speaks one wire API; offering only the models that speak it avoids a refused save.
  const layerAliases: Record<string, string[]> = Object.fromEntries(
    Object.entries(LAYER_APIS).map(([layer, api]) => [layer, state.models
      .filter((model) => model.enabled && model.provider_enabled && model.api === api).map((model) => model.alias)]),
  )
  const decisionAliases = state.models.filter((model) => model.enabled && model.provider_enabled && model.api === "systemone").map((model) => model.alias)
  const problems = showProblems ? catalogueProblems(providers, models) : { providers: {}, models: {} }

  return (
    <div className="mx-auto flex w-full max-w-6xl flex-col gap-6 p-4 @3xl:p-6 @5xl:p-8" data-screen="admin">
      <H1 sub="Les fournisseurs, les modèles et les rôles de l’assistant. Un enregistrement s’applique aux prochaines conversations et aux prochains runs.">
        Administration
      </H1>
      <StatusLine note={note} />
      {!state.files_in_sync && (
        <Callout tone="warn" title="Les fichiers du service ne correspondent plus au document enregistré">
          Quelqu’un a modifié <code className="font-mono">models.json</code> ou <code className="font-mono">config.json</code> à la main. Le document enregistré fait foi :
          le prochain enregistrement remplace ce qui a été édité.
        </Callout>
      )}
      {state.import_problem && (
        <Callout tone="warn" title="Les fichiers existants du service n’ont pas pu être importés">
          <p className="m-0 [overflow-wrap:anywhere]">{state.import_problem}</p>
          <p className="m-0 mt-1">
            Enregistrer le catalogue remplacerait <code className="font-mono">models.json</code> et <code className="font-mono">config.json</code> :
            l’enregistrement est refusé tant que vous ne confirmez pas.
          </p>
          <label className="mt-2 flex items-center gap-2 text-sm">
            <input type="checkbox" data-confirm-import checked={importConfirmed}
              onChange={(event) => setImportConfirmed(event.target.checked)} />
            Je confirme remplacer les fichiers existants par ce catalogue.
          </label>
        </Callout>
      )}

      <Tabs value={tab} onValueChange={(value: string | null) => setTab(value ?? "providers")}>
        <TabsList>
          <TabsTrigger value="providers">Fournisseurs</TabsTrigger>
          <TabsTrigger value="models">Modèles</TabsTrigger>
          <TabsTrigger value="assignments">Affectations</TabsTrigger>
          <TabsTrigger value="secrets">Secrets</TabsTrigger>
          <TabsTrigger value="limits">Telegram et limites</TabsTrigger>
          <TabsTrigger value="diagnostics">Diagnostic</TabsTrigger>
        </TabsList>

        <TabsContent value="providers" className="flex flex-col gap-4 pt-4">
          <ProviderList
            providers={providers} models={models} busy={busy} onSignedOut={onSignedOut}
            replace={editProviders} replaceModels={editModels} note={setNote} revision={state.revision}
            onSaved={adoptCredentials} savedState={state} redirectConfirmed={redirectConfirmed}
            confirmRedirect={setRedirectConfirmed} problems={problems.providers}
          />
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" variant="outline" data-action="add-provider" disabled={busy}
              onClick={() => editProviders([...providers, { id: "", base_url: "", connect_timeout_ms: 5000, request_timeout_ms: 600000, enabled: true }])}>
              <PlusIcon aria-hidden />Ajouter un fournisseur
            </Button>
            <Button size="sm" data-action="save-catalogue" disabled={busy} onClick={() => void saveCatalogue()}>
              <CheckIcon aria-hidden />Enregistrer les fournisseurs et les modèles
            </Button>
          </div>
          <p className="m-0 text-meta text-muted-foreground">
            Une URL personnalisée suffit pour un proxy : OmniRoute, OpenRouter, un serveur local. Rien n’est substitué
            automatiquement si un modèle est indisponible.
          </p>
        </TabsContent>

        <TabsContent value="models" className="flex flex-col gap-4 pt-4">
          <ModelList models={models} providers={providers} replace={editModels} problems={problems.models} />
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" variant="outline" data-action="add-model" disabled={busy || providers.length === 0}
              onClick={() => editModels([...models, { provider: providers[0]?.id.trim() ?? "", model: "", api: "chat", supports_tools: false, enabled: true }])}>
              <PlusIcon aria-hidden />Déclarer un modèle
            </Button>
            <Button size="sm" data-action="save-models" disabled={busy} onClick={() => void saveCatalogue()}>
              <CheckIcon aria-hidden />Enregistrer
            </Button>
          </div>
          <p className="m-0 text-meta text-muted-foreground">
            L’identifiant d’un modèle est opaque : <code className="font-mono">combo/claude-opus-5-5</code> derrière un proxy est
            un identifiant ordinaire. Un modèle retiré ne doit être nommé par aucun rôle.
          </p>
        </TabsContent>

        <TabsContent value="assignments" className="flex flex-col gap-4 pt-4">
          <AssignmentList
            agents={agents} layers={layers} aliases={aliases} layerAliases={layerAliases} defaultAgent={defaultAgent}
            replaceAgents={editAgents} replaceLayers={editLayers} replaceDefault={editDefaultAgent}
            workflowDecision={workflowDecision} workflowDecisionDefault={state.workflow_decision_default}
            decisionAliases={decisionAliases} replaceWorkflowDecision={editWorkflowDecision}
          />
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" data-action="save-assignments" disabled={busy} onClick={() => void saveAssignments()}>
              <CheckIcon aria-hidden />Enregistrer les affectations
            </Button>
          </div>
          <Callout tone="muted" title="Héritage">
            Une conversation garde le modèle qu’elle a choisi ; sinon la priorité est l’affectation du rôle, puis le modèle
            que nomme la définition du persona, puis le rôle par défaut. Un workflow garde le modèle de décision de sa version
            approuvée : changer le modèle de décision des workflows ne modifie que les nouvelles versions.
          </Callout>
        </TabsContent>

        <TabsContent value="secrets" className="flex flex-col gap-4 pt-4">
          {tab === "secrets" && <SecretsPanel onSignedOut={onSignedOut} />}
        </TabsContent>

        <TabsContent value="limits" className="flex flex-col gap-4 pt-4">
          {tab === "limits" && <LimitsPanel onSignedOut={onSignedOut} />}
        </TabsContent>

        <TabsContent value="diagnostics" className="flex flex-col gap-4 pt-4">
          <Diagnostics providers={providers} aliases={aliases} onSignedOut={onSignedOut} />
        </TabsContent>
      </Tabs>

      {state.last_change && (
        <p className="m-0 text-meta text-muted-foreground" data-section="admin-last-change">
          Dernière écriture : révision {state.last_change.revision}, {new Date(state.last_change.at).toLocaleString("fr-FR", { dateStyle: "medium", timeStyle: "short" })}.
        </p>
      )}
    </div>
  )
}

/** The alias a provider draft and upstream id make, so a form can offer what exists. */
function aliasFor(provider: string, model: string) {
  return `${provider.trim()}/${model.trim()}`
}

/**
 * Whether saving `draft` could send a usable credential somewhere it was not sent: an existing
 * connection with a credential whose address or key variable changes, or a new connection naming a
 * variable that may be set. The engine refuses those saves without consent; the screen offers the
 * consent where the edit is.
 */
function redirectsCredential(draft: ProviderDraft, saved: AdminProvider | undefined): boolean {
  if (!saved) return Boolean(draft.api_key_env?.trim())
  if (saved.credential === "missing") return false
  return draft.base_url.trim() !== saved.base_url || (draft.api_key_env?.trim() || undefined) !== (saved.api_key_env || undefined)
}

function ProviderList({ providers, models, busy, replace, replaceModels, note, revision, onSaved, savedState, onSignedOut, redirectConfirmed, confirmRedirect, problems }: {
  providers: ProviderDraft[]
  models: ModelDraft[]
  busy: boolean
  replace: (next: ProviderDraft[]) => void
  replaceModels: (next: ModelDraft[]) => void
  note: (note: Note | null) => void
  revision: number
  onSaved: (state: AdminState) => void
  savedState: AdminState
  onSignedOut: () => void
  redirectConfirmed: boolean
  confirmRedirect: (next: boolean) => void
  problems: Record<number, string>
}) {
  if (providers.length === 0) {
    return <Callout tone="muted" title="Aucun fournisseur">Ajoutez une connexion : son URL, sa clé, puis ses modèles.</Callout>
  }
  return (
    <div className="flex flex-col gap-3">
      {providers.map((provider, index) => (
        <ProviderCard
          key={`${provider.id}-${index}`} provider={provider} index={index} providers={providers} models={models} busy={busy}
          replace={replace} replaceModels={replaceModels} note={note} revision={revision} onSaved={onSaved}
          saved={savedState.providers.find((p) => p.id === provider.id)} onSignedOut={onSignedOut}
          redirectConfirmed={redirectConfirmed} confirmRedirect={confirmRedirect} problem={problems[index]}
        />
      ))}
    </div>
  )
}

function ProviderCard({ provider, index, providers, models, busy, replace, replaceModels, note, revision, onSaved, saved, onSignedOut, redirectConfirmed, confirmRedirect, problem }: {
  provider: ProviderDraft
  index: number
  providers: ProviderDraft[]
  models: ModelDraft[]
  busy: boolean
  replace: (next: ProviderDraft[]) => void
  replaceModels: (next: ModelDraft[]) => void
  note: (note: Note | null) => void
  revision: number
  onSaved: (state: AdminState) => void
  saved?: AdminProvider
  onSignedOut: () => void
  redirectConfirmed: boolean
  confirmRedirect: (next: boolean) => void
  problem?: string
}) {
  const [key, setKey] = useState("")
  const [storing, setStoring] = useState(false)
  const [found, setFound] = useState<AdminDiscovery | null>(null)
  const [tested, setTested] = useState<AdminConnectionTest | null>(null)
  const [probing, setProbing] = useState(false)
  const [filter, setFilter] = useState("")
  // The announced ids the owner ticked for import; nothing is added unless it is in here.
  const [selected, setSelected] = useState<Set<string>>(new Set())
  const [removing, setRemoving] = useState(false)

  const update = (patch: Partial<ProviderDraft>) => {
    const next = providers.map((entry, at) => (at === index ? { ...entry, ...patch } : entry))
    replace(next)
  }

  const store = async () => {
    if (!key.trim()) {
      note({ tone: "bad", text: "Saisissez une clé avant de l’enregistrer." })
      return
    }
    setStoring(true)
    note(null)
    try {
      const stored = await storeAdminKey(provider.id.trim(), key)
      setKey("")
      note({ tone: "ok", text: stored.replaced ? "Clé remplacée." : "Clé enregistrée : elle ne sera plus jamais affichée." })
      // The state carries the new credential, so the page refreshes rather than guessing it.
      onSaved(await getAdmin())
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      note({ tone: "bad", text: refusal(error) })
    } finally {
      setStoring(false)
    }
  }

  const clear = async () => {
    setStoring(true)
    note(null)
    try {
      await clearAdminKey(provider.id.trim())
      note({ tone: "ok", text: "Clé oubliée. La variable d’environnement que la connexion nomme reste utilisable." })
      onSaved(await getAdmin())
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      note({ tone: "bad", text: refusal(error) })
    } finally {
      setStoring(false)
    }
  }

  const probe = async () => {
    setProbing(true)
    note(null)
    try {
      setTested(await testConnection(provider.id.trim()))
      setFound(await discoverModels(provider.id.trim()))
      setSelected(new Set())
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      setTested(null)
      setFound(null)
      note({ tone: "bad", text: refusal(error) })
    } finally {
      setProbing(false)
    }
  }

  // An announced model is declared when the provider says so or when the draft already holds it.
  const known = new Set(models.filter((model) => model.provider.trim() === provider.id.trim()).map((model) => model.model.trim()))
  const isDeclared = (model: AdminDiscoveredModel) => model.declared || known.has(model.id)
  const needle = filter.trim().toLowerCase()
  const visible = (found?.models ?? []).filter((model) => !needle || model.id.toLowerCase().includes(needle))
  const pickable = visible.filter((model) => !isDeclared(model))
  // Only ids still announced and not yet declared count, so a stale tick never adds anything.
  const chosen = (found?.models ?? []).filter((model) => selected.has(model.id) && !isDeclared(model))
  const overCapacity = models.length + chosen.length > MAX_MODELS

  const toggle = (id: string, on: boolean) => setSelected((current) => {
    const next = new Set(current)
    if (on) next.add(id)
    else next.delete(id)
    return next
  })

  // Importing keeps every declared model and adds only the announced ones the owner selected.
  const importSelected = () => {
    if (chosen.length === 0) return
    if (overCapacity) {
      note({ tone: "bad", text: `Cet ajout dépasserait la limite de ${MAX_MODELS} modèles (${models.length} déclarés, ${chosen.length} sélectionnés) : désélectionnez-en ou retirez des modèles. Rien n’a été ajouté.` })
      return
    }
    const added: ModelDraft[] = chosen.map((model: AdminDiscoveredModel) => ({
      provider: provider.id.trim(), model: model.id, api: "chat",
      context_window: model.context_window, max_output_tokens: model.max_output_tokens,
      supports_tools: model.supports_tools, enabled: true,
    }))
    // The same array the model list renders, so the additions are visible in the other tab.
    replaceModels([...models, ...added])
    setSelected(new Set())
    note({ tone: "ok", text: `${added.length} modèle(s) ajouté(s) au brouillon : enregistrez pour les retenir.` })
  }

  const remove = () => {
    const id = provider.id.trim()
    replace(providers.filter((_, at) => at !== index))
    if (id) replaceModels(models.filter((model) => model.provider.trim() !== id))
    note({ tone: "ok", text: `${provider.label?.trim() || id || "Fournisseur"} retiré du brouillon avec ses modèles : enregistrez pour le retenir.` })
  }
  const declaredCount = provider.id.trim() ? models.filter((model) => model.provider.trim() === provider.id.trim()).length : 0

  const credential = CREDENTIAL[saved?.credential ?? "missing"] ?? CREDENTIAL.missing

  return (
    <section data-provider={provider.id || `nouveau-${index}`} className="flex flex-col gap-3 rounded-xl border bg-card px-4 py-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="m-0 font-heading text-lead font-semibold [overflow-wrap:anywhere]">{provider.label?.trim() || provider.id.trim() || "Nouveau fournisseur"}</h3>
        <Pill tone={credential.tone} data-credential={saved?.credential ?? "missing"}>{credential.label}</Pill>
      </div>
      {problem && <p role="alert" className="m-0 text-meta text-destructive" data-problem>{problem}</p>}
      <div className="flex flex-wrap items-center gap-2">
        <Field className="min-w-40 flex-1">
          <FieldLabel htmlFor={`provider-label-${index}`}>Nom affiché</FieldLabel>
          <Input id={`provider-label-${index}`} value={provider.label ?? ""} placeholder="OmniRoute du homelab" data-provider-label
            onChange={(event: { target: { value: string } }) => update({ label: event.target.value })} />
        </Field>
        <Field className="min-w-40 flex-1">
          <FieldLabel htmlFor={`provider-id-${index}`}>Identifiant</FieldLabel>
          <Input id={`provider-id-${index}`} value={provider.id} placeholder="omniroute" data-provider-id
            onChange={(event: { target: { value: string } }) => update({ id: event.target.value })} />
        </Field>
        <Field className="min-w-48 flex-[2_1_20rem]">
          <FieldLabel htmlFor={`provider-url-${index}`}>URL de base</FieldLabel>
          <Input id={`provider-url-${index}`} value={provider.base_url} placeholder="https://omniroute.example/v1" data-provider-url
            onChange={(event: { target: { value: string } }) => update({ base_url: event.target.value })} />
        </Field>
        <Pill tone={provider.enabled ? "ok" : "muted"}>{provider.enabled ? "active" : "désactivée"}</Pill>
      </div>
      <div className="flex flex-wrap gap-2">
        <Field className="min-w-40 flex-1">
          <FieldLabel htmlFor={`provider-env-${index}`}>Variable de repli</FieldLabel>
          <Input id={`provider-env-${index}`} data-provider-env value={provider.api_key_env ?? ""} placeholder="ASSISTANT_KEY"
            onChange={(event: { target: { value: string } }) => update({ api_key_env: event.target.value })} />
        </Field>
        <Field className="min-w-32">
          <FieldLabel htmlFor={`provider-connect-${index}`}>Délai de connexion (ms)</FieldLabel>
          <Input id={`provider-connect-${index}`} type="number" value={String(provider.connect_timeout_ms)}
            onChange={(event: { target: { value: string } }) => update({ connect_timeout_ms: Number(event.target.value) || 0 })} />
        </Field>
        <Field className="min-w-32">
          <FieldLabel htmlFor={`provider-request-${index}`}>Délai de réponse (ms)</FieldLabel>
          <Input id={`provider-request-${index}`} type="number" value={String(provider.request_timeout_ms)}
            onChange={(event: { target: { value: string } }) => update({ request_timeout_ms: Number(event.target.value) || 0 })} />
        </Field>
        <Field className="min-w-32">
          <FieldLabel htmlFor={`provider-format-${index}`}>Format du catalogue</FieldLabel>
          <select id={`provider-format-${index}`} className="h-9 rounded-md border bg-background px-2 text-sm"
            value={provider.catalog_format ?? ""} onChange={(event) => update({ catalog_format: event.target.value === "omniroute" ? "omniroute" : undefined })}>
            <option value="">OpenAI standard</option>
            <option value="omniroute">OmniRoute (paliers d’effort)</option>
          </select>
        </Field>
        <label className="flex items-center gap-2 self-end pb-2 text-sm">
          <input type="checkbox" checked={provider.enabled} onChange={(event) => update({ enabled: event.target.checked })} />
          Activée
        </label>
      </div>
      <div className="flex flex-wrap items-end gap-2">
        <Field className="min-w-56 flex-1">
          <FieldLabel htmlFor={`provider-key-${index}`}>Clé</FieldLabel>
          <Input id={`provider-key-${index}`} type="password" value={key} autoComplete="off" data-provider-key
            placeholder={saved?.credential === "stored" ? "remplacer la clé enregistrée" : "coller la clé une fois"}
            onChange={(event: { target: { value: string } }) => setKey(event.target.value)} />
        </Field>
        <Button size="sm" variant="outline" disabled={busy || storing} data-action="store-key" onClick={() => void store()}>
          <KeyIcon aria-hidden />Enregistrer la clé
        </Button>
        {saved?.credential === "stored" && (
          <Button size="sm" variant="ghost" disabled={busy || storing} data-action="clear-key" onClick={() => void clear()}>
            <TrashIcon aria-hidden />Oublier la clé
          </Button>
        )}
        <Button size="sm" variant="outline" disabled={busy || probing || !provider.id.trim()} data-action="probe" onClick={() => void probe()}>
          <PlugsConnectedIcon aria-hidden />{probing ? "Test…" : "Tester et lister les modèles"}
        </Button>
        {!removing && (
          <Button size="sm" variant="ghost" disabled={busy} data-action="remove-provider" onClick={() => setRemoving(true)}>
            <TrashIcon aria-hidden />Retirer ce fournisseur
          </Button>
        )}
      </div>
      {removing && (
        <Callout tone="warn" title="Retirer ce fournisseur ?">
          <p className="m-0">
            Retirer {provider.label?.trim() || provider.id.trim() || "ce fournisseur"} et {declaredCount === 1 ? "son modèle" : `ses ${declaredCount} modèles`} du
            brouillon. Rien n’est écrit tant que vous n’enregistrez pas ; un rôle qui nomme encore l’un de ces modèles fera refuser l’enregistrement.
          </p>
          <div className="mt-2 flex flex-wrap gap-2">
            <Button size="sm" variant="destructive" data-action="confirm-remove-provider" onClick={remove}>
              <TrashIcon aria-hidden />Confirmer le retrait
            </Button>
            <Button size="sm" variant="outline" data-action="cancel-remove-provider" onClick={() => setRemoving(false)}>
              Annuler le retrait
            </Button>
          </div>
        </Callout>
      )}
      {tested && (
        <p className="m-0 text-meta" data-connection-test={tested.ok ? "ok" : "failed"}>
          {tested.ok
            ? `Connexion établie en ${tested.elapsed_ms} ms, ${tested.models ?? 0} modèle(s) annoncé(s).`
            : `Connexion refusée : ${tested.error ?? "pas de réponse"}.`}
        </p>
      )}
      {found && found.models.length > 0 && (
        <div className="flex flex-col gap-2" data-section="announced-models">
          <p className="m-0 text-meta text-muted-foreground">
            {plural(found.models.length, "modèle annoncé", "modèles annoncés")}, dont {found.models.filter(isDeclared).length} déjà déclaré(s).
            Cochez ceux à ajouter : rien n’est importé sans sélection.
          </p>
          <div className="flex flex-wrap items-end gap-2">
            <Field className="min-w-48 flex-1">
              <FieldLabel htmlFor={`provider-filter-${index}`}>Filtrer les modèles annoncés</FieldLabel>
              <Input id={`provider-filter-${index}`} type="search" value={filter} placeholder="claude, gpt, deepseek…" data-announced-filter
                onChange={(event: { target: { value: string } }) => setFilter(event.target.value)} />
            </Field>
            <Button size="sm" variant="outline" disabled={pickable.length === 0} data-action="select-visible"
              onClick={() => setSelected((current) => new Set([...current, ...pickable.map((model) => model.id)]))}>
              Sélectionner les modèles visibles
            </Button>
            <Button size="sm" variant="ghost" disabled={selected.size === 0} data-action="clear-selection" onClick={() => setSelected(new Set())}>
              Tout désélectionner
            </Button>
          </div>
          <ul className="m-0 flex max-h-64 list-none flex-col gap-0.5 overflow-y-auto rounded-md border bg-background p-2" data-announced-list>
            {visible.length === 0 && <li className="text-meta text-muted-foreground">Aucun modèle annoncé ne correspond au filtre.</li>}
            {visible.map((model) => (
              <li key={model.id} data-announced={model.id} className="flex flex-wrap items-center gap-2 text-sm">
                <label className="flex min-w-0 items-center gap-2 [overflow-wrap:anywhere]">
                  <input type="checkbox" disabled={isDeclared(model)} checked={isDeclared(model) || selected.has(model.id)}
                    onChange={(event) => toggle(model.id, event.target.checked)} />
                  <span>{model.id}</span>
                </label>
                {isDeclared(model) && <Pill tone="ok">déclaré</Pill>}
              </li>
            ))}
          </ul>
          <p className={`m-0 text-meta ${overCapacity ? "text-destructive" : "text-muted-foreground"}`} data-import-summary>
            {chosen.length === 0
              ? "Aucun modèle sélectionné."
              : `${plural(chosen.length, "modèle sélectionné", "modèles sélectionnés")} à ajouter : ${models.length + chosen.length} sur ${MAX_MODELS} modèles au total.`}
            {overCapacity && ` La limite de ${MAX_MODELS} modèles serait dépassée.`}
          </p>
          <div>
            <Button size="sm" variant="outline" disabled={busy || chosen.length === 0} data-action="import-models" onClick={importSelected}>
              <CopySimpleIcon aria-hidden />Ajouter la sélection
            </Button>
          </div>
        </div>
      )}
      {redirectsCredential(provider, saved) && (
        <Callout tone="warn" title="Une clé utilisable serait envoyée ailleurs">
          <p className="m-0">
            {saved
              ? "Cette connexion a une clé utilisable (enregistrée ou dans sa variable d’environnement) et son adresse ou sa variable change : la clé servirait la nouvelle configuration."
              : "Cette nouvelle connexion nomme une variable d’environnement : si elle est définie, sa clé serait envoyée à cette adresse."}{" "}
            L’enregistrement sera refusé tant que vous ne consentez pas explicitement à ce changement.
          </p>
          <label className="mt-2 flex items-center gap-2 text-sm">
            <input type="checkbox" data-confirm-redirect checked={redirectConfirmed}
              onChange={(event) => confirmRedirect(event.target.checked)} />
            Je consens à ce que cette clé serve cette connexion telle que modifiée.
          </label>
        </Callout>
      )}
      {saved && saved.header_names.length > 0 && (
        <p className="m-0 text-meta text-muted-foreground" data-header-names>
          En-têtes supplémentaires de cette connexion : {saved.header_names.join(", ")}. Leurs valeurs ne sont
          jamais affichées ; un enregistrement les conserve.
        </p>
      )}
      <p className="m-0 text-meta text-muted-foreground">
        Révision {revision}. Une clé n’est jamais réaffichée ni journalisée ; elle est écrite dans le fichier privé du foyer.
      </p>
    </section>
  )
}

function ModelList({ models, providers, replace, problems }: {
  models: ModelDraft[]
  providers: ProviderDraft[]
  replace: (next: ModelDraft[]) => void
  problems: Record<number, string>
}) {
  if (models.length === 0) return <Callout tone="muted" title="Aucun modèle">Déclarez un modèle ou importez ceux qu’une connexion annonce.</Callout>
  return (
    <div className="flex flex-col gap-2">
      {models.map((model, index) => {
        const update = (patch: Partial<ModelDraft>) => replace(models.map((entry, at) => (at === index ? { ...entry, ...patch } : entry)))
        const alias = aliasFor(model.provider, model.model)
        return (
          <section key={index} data-model={alias} className="flex flex-col gap-2 rounded-lg border bg-card px-3 py-2">
            <div className="flex flex-wrap items-end gap-2">
              <Field className="min-w-32">
                <FieldLabel htmlFor={`model-provider-${index}`}>Connexion</FieldLabel>
                <select id={`model-provider-${index}`} className="h-9 rounded-md border bg-background px-2 text-sm"
                  value={model.provider} onChange={(event) => update({ provider: event.target.value })}>
                  {providers.map((provider) => <option key={provider.id} value={provider.id}>{provider.id || "(sans nom)"}</option>)}
                </select>
              </Field>
              <Field className="min-w-56 flex-1">
                <FieldLabel htmlFor={`model-id-${index}`}>Identifiant distant</FieldLabel>
                <Input id={`model-id-${index}`} value={model.model} placeholder="combo/claude-opus-5-5" data-model-id
                  onChange={(event: { target: { value: string } }) => update({ model: event.target.value })} />
              </Field>
              <Field className="min-w-28">
                <FieldLabel htmlFor={`model-api-${index}`}>API</FieldLabel>
                <select id={`model-api-${index}`} className="h-9 rounded-md border bg-background px-2 text-sm"
                  value={model.api} onChange={(event) => update({ api: event.target.value as ModelDraft["api"] })}>
                  <option value="chat">Conversation</option>
                  <option value="systemone">Décision (System One)</option>
                  <option value="fim">Complétion (FIM)</option>
                </select>
              </Field>
              <Field className="min-w-28">
                <FieldLabel htmlFor={`model-context-${index}`}>Contexte</FieldLabel>
                <Input id={`model-context-${index}`} type="number" value={model.context_window === undefined ? "" : String(model.context_window)}
                  onChange={(event: { target: { value: string } }) => update({ context_window: event.target.value ? Number(event.target.value) : undefined })} />
              </Field>
              <Field className="min-w-24">
                <FieldLabel htmlFor={`model-output-${index}`}>Sortie max</FieldLabel>
                <Input id={`model-output-${index}`} type="number" value={model.max_output_tokens === undefined ? "" : String(model.max_output_tokens)}
                  onChange={(event: { target: { value: string } }) => update({ max_output_tokens: event.target.value ? Number(event.target.value) : undefined })} />
              </Field>
              <label className="flex items-center gap-2 pb-2 text-sm">
                <input type="checkbox" checked={model.supports_tools} onChange={(event) => update({ supports_tools: event.target.checked })} />outils
              </label>
              <label className="flex items-center gap-2 pb-2 text-sm">
                <input type="checkbox" checked={model.enabled} onChange={(event) => update({ enabled: event.target.checked })} />active
              </label>
              <Button size="sm" variant="ghost" aria-label={`Retirer ${alias}`} disabled={models.length <= 1}
                onClick={() => replace(models.filter((_, at) => at !== index))}><TrashIcon aria-hidden /></Button>
            </div>
            {problems[index] && <p role="alert" className="m-0 text-meta text-destructive" data-problem>{problems[index]}</p>}
            <p className="m-0 font-mono text-meta text-muted-foreground [overflow-wrap:anywhere]">
              {alias}
              {model.variants && Object.keys(model.variants).length > 0 && (
                <span data-variants className="ml-2 font-sans">variantes : {Object.keys(model.variants).join(", ")}</span>
              )}
            </p>
          </section>
        )
      })}
    </div>
  )
}

/** The wire API each layer requires, as the engine checks it. */
const LAYER_APIS: Record<string, string> = { reflex: "fim", instinct: "systemone", metacognition: "chat" }

function AssignmentList({ agents, layers, aliases, layerAliases, defaultAgent, replaceAgents, replaceLayers, replaceDefault, workflowDecision, workflowDecisionDefault, decisionAliases, replaceWorkflowDecision }: {
  agents: AdminAssignment[]
  layers: AdminAssignment[]
  aliases: string[]
  layerAliases: Record<string, string[]>
  defaultAgent: string
  replaceAgents: (next: AdminAssignment[]) => void
  replaceLayers: (next: AdminAssignment[]) => void
  replaceDefault: (next: string) => void
  workflowDecision: string
  workflowDecisionDefault: string
  decisionAliases: string[]
  replaceWorkflowDecision: (next: string) => void
}) {
  const used = useMemo(() => new Set([...agents, ...layers].map((assignment) => assignment.model)), [agents, layers])
  const [newRole, setNewRole] = useState("")
  const [newModel, setNewModel] = useState("")
  const [newVariant, setNewVariant] = useState("")
  const [roleError, setRoleError] = useState<string | null>(null)

  const addRole = () => {
    const role = newRole.trim()
    const model = newModel || aliases[0] || ""
    if (!role) {
      setRoleError("Nommez le rôle avant de l’ajouter.")
      return
    }
    if (agents.some((agent) => agent.role === role)) {
      setRoleError(`Le rôle ${role} existe déjà : modifiez son modèle dans la liste.`)
      return
    }
    if (!model) {
      setRoleError("Aucun modèle activé à affecter : déclarez-en un d’abord.")
      return
    }
    replaceAgents([...agents, { role, model, variant: newVariant.trim() || undefined }])
    setNewRole("")
    setNewVariant("")
    setRoleError(null)
  }

  return (
    <div className="flex flex-col gap-4">
      <section data-section="admin-layers" className="flex flex-col gap-2 rounded-xl border bg-card px-4 py-3">
        <H2>Couches</H2>
        <p className="m-0 text-meta text-muted-foreground">La couche Décision est le modèle typé de la décision des permissions ; elle n’est jamais un modèle de conversation. Le modèle des étapes <code className="font-mono">decide</code> des workflows se règle dans la section « Décision des workflows ».</p>
        {layers.map((layer, index) => (
          <div key={layer.role} data-layer={layer.role} className="flex flex-wrap items-end gap-2">
            <p className="m-0 min-w-36 pb-2 font-medium">{roleLabel(layer.role)}</p>
            <Field className="min-w-56 flex-1">
              <FieldLabel htmlFor={`layer-model-${index}`}>Modèle de la couche {roleLabel(layer.role)}</FieldLabel>
              <select id={`layer-model-${index}`} className="h-9 rounded-md border bg-background px-2 text-sm" value={layer.model}
                onChange={(event) => replaceLayers(layers.map((entry, at) => (at === index ? { ...entry, model: event.target.value } : entry)))}>
                {!(layerAliases[layer.role] ?? aliases).includes(layer.model) && <option value={layer.model}>{layer.model} (indisponible)</option>}
                {(layerAliases[layer.role] ?? aliases).map((alias) => <option key={alias} value={alias}>{alias}</option>)}
              </select>
            </Field>
            <Button size="sm" variant="ghost" aria-label={`Retirer la couche ${roleLabel(layer.role)}`} data-action="remove-layer"
              onClick={() => replaceLayers(layers.filter((_, at) => at !== index))}>
              <TrashIcon aria-hidden />
            </Button>
          </div>
        ))}
        <div className="flex flex-wrap gap-2">
          {["reflex", "instinct", "metacognition"].filter((role) => !layers.some((layer) => layer.role === role)).map((role) => (
            <Button key={role} size="sm" variant="outline" disabled={!layerAliases[role]?.length}
              title={layerAliases[role]?.length ? undefined : `Aucun modèle activé dont l’API est ${LAYER_APIS[role]}`}
              onClick={() => replaceLayers([...layers, { role, model: layerAliases[role][0] }])}>
              <PlusIcon aria-hidden />Ajouter la couche {roleLabel(role)}
            </Button>
          ))}
        </div>
        <p className="m-0 text-meta text-muted-foreground">Retirer une couche la fait revenir à l’héritage : le rôle par défaut s’applique.</p>
      </section>

      <section data-section="admin-agents" className="flex flex-col gap-2 rounded-xl border bg-card px-4 py-3">
        <H2>Rôles</H2>
        <Field className="max-w-64">
          <FieldLabel htmlFor="admin-default-agent">Rôle par défaut</FieldLabel>
          <Input id="admin-default-agent" value={defaultAgent} onChange={(event: { target: { value: string } }) => replaceDefault(event.target.value)} />
        </Field>
        {agents.map((agent, index) => (
          <div key={agent.role} data-agent={agent.role} className="flex flex-wrap items-end gap-2">
            <p className="m-0 min-w-36 pb-2 font-medium">{roleLabel(agent.role)}</p>
            <Field className="min-w-56 flex-1">
              <FieldLabel htmlFor={`agent-model-${index}`}>Modèle du rôle {roleLabel(agent.role)}</FieldLabel>
              <select id={`agent-model-${index}`} className="h-9 rounded-md border bg-background px-2 text-sm" value={agent.model}
                onChange={(event) => replaceAgents(agents.map((entry, at) => (at === index ? { ...entry, model: event.target.value } : entry)))}>
                {!aliases.includes(agent.model) && <option value={agent.model}>{agent.model} (indisponible)</option>}
                {aliases.map((alias) => <option key={alias} value={alias}>{alias}</option>)}
              </select>
            </Field>
            <Button size="sm" variant="ghost" aria-label={`Retirer le rôle ${roleLabel(agent.role)}`} data-action="remove-agent"
              disabled={agent.role === defaultAgent} title={agent.role === defaultAgent ? "Le rôle par défaut ne peut pas être retiré." : undefined}
              onClick={() => replaceAgents(agents.filter((_, at) => at !== index))}>
              <TrashIcon aria-hidden />
            </Button>
          </div>
        ))}
        <div className="flex flex-wrap items-end gap-2" data-section="admin-add-agent">
          <Field className="min-w-40">
            <FieldLabel htmlFor="admin-new-role">Nom du nouveau rôle</FieldLabel>
            <Input id="admin-new-role" value={newRole} placeholder="researcher"
              onChange={(event: { target: { value: string } }) => { setNewRole(event.target.value); setRoleError(null) }} />
          </Field>
          <Field className="min-w-56 flex-1">
            <FieldLabel htmlFor="admin-new-role-model">Modèle du nouveau rôle</FieldLabel>
            <select id="admin-new-role-model" className="h-9 rounded-md border bg-background px-2 text-sm"
              value={newModel || aliases[0] || ""} onChange={(event) => setNewModel(event.target.value)}>
              {aliases.map((alias) => <option key={alias} value={alias}>{alias}</option>)}
            </select>
          </Field>
          <Field className="min-w-32">
            <FieldLabel htmlFor="admin-new-role-variant">Variante du nouveau rôle (facultatif)</FieldLabel>
            <Input id="admin-new-role-variant" value={newVariant} placeholder="high"
              onChange={(event: { target: { value: string } }) => setNewVariant(event.target.value)} />
          </Field>
          <Button size="sm" variant="outline" data-action="add-agent" onClick={addRole}>
            <PlusIcon aria-hidden />Ajouter le rôle
          </Button>
        </div>
        {roleError && <p role="alert" className="m-0 text-meta text-destructive" data-problem>{roleError}</p>}
        <p className="m-0 text-meta text-muted-foreground">
          {plural(used.size, "modèle utilisé par les affectations", "modèles utilisés par les affectations")}. Les personas
          choisissent le leur dans leur définition ; leurs conversations gardent celui qu’elles ont déjà.
        </p>
      </section>

      <section data-section="admin-workflow-decision" className="flex flex-col gap-2 rounded-xl border bg-card px-4 py-3">
        <H2>Décision des workflows</H2>
        <Field className="max-w-lg">
          <FieldLabel htmlFor="admin-workflow-decision">Modèle de décision des workflows</FieldLabel>
          <select id="admin-workflow-decision" className="h-9 rounded-md border bg-background px-2 text-sm" value={workflowDecision}
            onChange={(event) => replaceWorkflowDecision(event.target.value)}>
            <option value="">Par défaut ({workflowDecisionDefault})</option>
            {workflowDecision && !decisionAliases.includes(workflowDecision) && <option value={workflowDecision}>{workflowDecision} (indisponible)</option>}
            {decisionAliases.map((alias) => <option key={alias} value={alias}>{alias}</option>)}
          </select>
        </Field>
        <p className="m-0 text-meta text-muted-foreground">
          S’applique aux nouvelles versions de workflow dont l’étape <code className="font-mono">decide</code> ne nomme aucun modèle ; les
          versions approuvées gardent le leur. Indépendant de la couche Décision (<code className="font-mono">instinct</code>), qui règle les
          permissions.
        </p>
      </section>
    </div>
  )
}

const secretDate = (raw: string) => {
  const date = new Date(raw)
  return Number.isNaN(date.getTime()) ? raw : date.toLocaleString("fr-FR", { dateStyle: "medium", timeStyle: "short" })
}

const vaultStateLabel = (state: string) => {
  if (state === "unlocked") return "Coffre : déverrouillé"
  if (state === "locked:key_missing") return "verrouillé : clé absente"
  if (state === "locked:key_wrong") return "verrouillé : clé incorrecte"
  return "Coffre : verrouillé"
}

/**
 * The owner's named secrets: the vault state, list names and when each was set, store one value
 * once behind a password field that is cleared afterwards, and delete with confirmation. A
 * value is never shown again, edit controls are disabled while the vault is locked, and the
 * page says where else a secret may be referenced by name.
 */
function SecretsPanel({ onSignedOut }: { onSignedOut: () => void }) {
  const [status, setStatus] = useState<"loading" | "ready" | "error">("loading")
  const [loadError, setLoadError] = useState<string | null>(null)
  const [items, setItems] = useState<AdminSecretItem[]>([])
  const [vaultState, setVaultState] = useState("unlocked")
  const [name, setName] = useState("")
  const [value, setValue] = useState("")
  const [busy, setBusy] = useState(false)
  const [confirming, setConfirming] = useState<string | null>(null)
  const [note, setNote] = useState<Note | null>(null)

  const read = useCallback(async () => {
    setLoadError(null)
    try {
      const listed = await listAdminSecrets()
      setItems(listed.items)
      setVaultState(listed.state)
      setStatus("ready")
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      setLoadError(describe(error))
      setStatus("error")
    }
  }, [onSignedOut])

  useEffect(() => { void read() }, [read])

  const locked = vaultState !== "unlocked"

  const store = async () => {
    if (busy || locked) return
    setBusy(true)
    setNote(null)
    try {
      await storeAdminSecret(name.trim(), value)
      setName("")
      setValue("")
      const listed = await listAdminSecrets()
      setItems(listed.items)
      setVaultState(listed.state)
      setNote({ tone: "ok", text: "Secret enregistré : sa valeur ne sera plus jamais affichée." })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      setNote({ tone: "bad", text: refusal(error) })
    } finally {
      setBusy(false)
    }
  }

  const remove = async (target: string) => {
    if (busy || locked) return
    setBusy(true)
    setNote(null)
    try {
      await deleteAdminSecret(target)
      setConfirming(null)
      const listed = await listAdminSecrets()
      setItems(listed.items)
      setVaultState(listed.state)
      setNote({ tone: "ok", text: `Secret ${target} supprimé.` })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      setNote({ tone: "bad", text: refusal(error) })
    } finally {
      setBusy(false)
    }
  }

  return (
    <section data-section="admin-secrets" className="flex flex-col gap-3 rounded-xl border bg-card px-4 py-3">
      <H2>Secrets</H2>
      <p className="m-0 text-meta text-muted-foreground">
        {"Ne collez jamais un secret dans la conversation : enregistrez-le ici, puis nommez-le dans une configuration ({secret:nom})."}
      </p>
      <StatusLine note={note} />
      {status === "loading" && <Loading rows={2} label="Secrets" />}
      {status === "error" && (
        <>
          <Callout tone="bad" title="Lecture impossible">{loadError ?? "Les secrets n’ont pas pu être lus."}</Callout>
          <Button size="sm" variant="outline" onClick={() => void read()}><ArrowClockwiseIcon aria-hidden />Réessayer</Button>
        </>
      )}
      {status === "ready" && (
        <>
          <p data-vault-state={vaultState} className="m-0 text-sm font-medium">
            {vaultStateLabel(vaultState)}
          </p>
          {locked && (
            <Callout tone="warn" title="Coffre verrouillé">
              <p className="m-0">Les secrets ne peuvent pas être lus ni modifiés tant que le coffre est verrouillé. Fournissez la clé attendue ou initialisez-la avec <code className="font-mono">assistant vault init</code>.</p>
            </Callout>
          )}
          {items.length === 0
            ? <p className="m-0 text-meta text-muted-foreground">Aucun secret enregistré.</p>
            : (
              <ul className="m-0 flex list-none flex-col gap-2 p-0" data-secret-list>
                {items.map((item) => (
                  <li key={item.name} data-secret={item.name} className="flex flex-col gap-2 rounded-lg border bg-background px-3 py-2">
                    <div className="flex flex-wrap items-center gap-2">
                      <code className="font-mono text-sm [overflow-wrap:anywhere]">{item.name}</code>
                      <span className="text-meta text-muted-foreground">défini le {secretDate(item.set_at)}</span>
                      <Button size="sm" variant="ghost" className="ml-auto" disabled={busy || locked}
                        aria-label={`Supprimer le secret ${item.name}`} data-action="delete-secret"
                        onClick={() => setConfirming(item.name)}>
                        <TrashIcon aria-hidden />Supprimer
                      </Button>
                    </div>
                    {confirming === item.name && (
                      <Callout tone="warn" title={`Supprimer le secret ${item.name} ?`}>
                        <p className="m-0">La valeur enregistrée sera effacée ; une configuration qui la nomme ne pourra plus lire ce secret.</p>
                        <div className="mt-2 flex flex-wrap gap-2">
                          <Button size="sm" variant="destructive" disabled={busy || locked} data-action="confirm-delete-secret"
                            onClick={() => void remove(item.name)}>
                            <TrashIcon aria-hidden />Confirmer la suppression
                          </Button>
                          <Button size="sm" variant="outline" disabled={busy} data-action="cancel-delete-secret"
                            onClick={() => setConfirming(null)}>
                            Annuler
                          </Button>
                        </div>
                      </Callout>
                    )}
                  </li>
                ))}
              </ul>
            )}
          <div className="flex flex-wrap items-end gap-2">
            <Field className="min-w-44 flex-1">
              <FieldLabel htmlFor="secret-name">Nom du secret</FieldLabel>
              <Input id="secret-name" data-secret-name value={name} placeholder="telegram_bot_token" disabled={locked}
                onChange={(event: { target: { value: string } }) => setName(event.target.value)} />
            </Field>
            <Field className="min-w-64 flex-[2_1_18rem]">
              <FieldLabel htmlFor="secret-value">Valeur</FieldLabel>
              <Input id="secret-value" type="password" data-secret-value autoComplete="off" value={value} disabled={locked}
                placeholder="coller la valeur une fois"
                onChange={(event: { target: { value: string } }) => setValue(event.target.value)} />
            </Field>
            <Button size="sm" disabled={busy || locked} data-action="store-secret" onClick={() => void store()}>
              <KeyIcon aria-hidden />Enregistrer le secret
            </Button>
          </div>
          <p className="m-0 text-meta text-muted-foreground">
            Un nom accepte les lettres minuscules, les chiffres et « _ » (40 caractères au plus) ; une valeur fait de 1 à 4096 octets.
            La valeur n’est jamais réaffichée ni journalisée. Le coffre est chiffré sur disque ; sa clé n’est jamais dans une sauvegarde.
          </p>
        </>
      )}
    </section>
  )
}

type LimitsDraft = {
  quiet_start: string
  quiet_end: string
  notify_enabled: boolean
  max_per_hour: string
  web_url: string
  digest_at: string
  digest_off: boolean
  auto_per_persona: string
  auto_total: string
  auto_per_hour: string
}

function draftFromSettings(settings: AdminSettingsState): LimitsDraft {
  const telegram = settings.telegram
  return {
    quiet_start: telegram?.quiet_start ?? "22:00",
    quiet_end: telegram?.quiet_end ?? "08:00",
    notify_enabled: telegram?.notify_enabled ?? false,
    max_per_hour: String(telegram?.max_per_hour ?? 6),
    web_url: telegram?.web_url ?? "",
    digest_at: telegram?.digest_at ?? "08:00",
    digest_off: telegram !== null && telegram.digest_at === null,
    auto_per_persona: String(settings.auto_tasks.per_persona),
    auto_total: String(settings.auto_tasks.total),
    auto_per_hour: String(settings.auto_tasks.per_hour),
  }
}

/**
 * Telegram et limites: quiet hours, notifications, web link and morning digest, beside the
 * automatic-task bounds. A save names the revision read and replaces both files; the answer
 * says when it applies, and the screen tells the owner it waits for the next start.
 */
function LimitsPanel({ onSignedOut }: { onSignedOut: () => void }) {
  const [status, setStatus] = useState<"loading" | "ready" | "error">("loading")
  const [loadError, setLoadError] = useState<string | null>(null)
  const [settings, setSettings] = useState<AdminSettingsState | null>(null)
  const [draft, setDraft] = useState<LimitsDraft | null>(null)
  const [applies, setApplies] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [note, setNote] = useState<Note | null>(null)

  const read = useCallback(async () => {
    setLoadError(null)
    try {
      const next = await getAdminSettings()
      setSettings(next)
      setDraft(draftFromSettings(next))
      setApplies(null)
      setStatus("ready")
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      setLoadError(describe(error))
      setStatus("error")
    }
  }, [onSignedOut])

  useEffect(() => { void read() }, [read])

  const update = (patch: Partial<LimitsDraft>) => setDraft((current) => (current ? { ...current, ...patch } : current))

  const save = async () => {
    if (!settings || !draft || busy) return
    const telegram: AdminTelegramSettings | null = settings.telegram === null ? null : {
      quiet_start: draft.quiet_start,
      quiet_end: draft.quiet_end,
      notify_enabled: draft.notify_enabled,
      max_per_hour: Number(draft.max_per_hour) || 0,
      web_url: draft.web_url.trim() ? draft.web_url.trim() : null,
      digest_at: draft.digest_off ? null : draft.digest_at,
    }
    const auto_tasks: AdminAutoTaskSettings = {
      per_persona: Number(draft.auto_per_persona) || 0,
      total: Number(draft.auto_total) || 0,
      per_hour: Number(draft.auto_per_hour) || 0,
    }
    setBusy(true)
    setNote(null)
    try {
      const next = await writeAdminSettings(settings.revision, telegram, auto_tasks)
      setSettings(next)
      setDraft(draftFromSettings(next))
      setApplies(next.applies)
      setNote({ tone: "ok", text: "Réglages enregistrés." })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      if (error instanceof EngineError && error.status === 409 && error.code === "settings_changed") {
        await read()
      }
      setNote({ tone: "bad", text: refusal(error) })
    } finally {
      setBusy(false)
    }
  }

  if (status === "loading") return <div className="p-2"><Loading rows={3} label="Réglages" /></div>
  if (status === "error" || !settings || !draft) {
    return (
      <section data-section="admin-limits" className="flex flex-col gap-3">
        <Callout tone="bad" title="Lecture impossible">{loadError ?? "Les réglages n’ont pas pu être lus."}</Callout>
        <Button size="sm" variant="outline" onClick={() => void read()}><ArrowClockwiseIcon aria-hidden />Réessayer</Button>
      </section>
    )
  }

  return (
    <section data-section="admin-limits" className="flex flex-col gap-4">
      <H2>Telegram et limites</H2>
      <StatusLine note={note} />
      {settings.telegram === null && (
        <Callout tone="muted" title="Telegram n’est pas configuré">
          Aucun fichier <code className="font-mono">config/telegram.json</code> : les réglages Telegram (heures calmes, notifications,
          lien et résumé du matin) ne sont pas disponibles. Créez ce fichier pour les régler ici ; les limites des tâches
          automatiques restent réglables.
        </Callout>
      )}
      {settings.telegram !== null && (
        <div className="flex flex-col gap-3 rounded-xl border bg-card px-4 py-3">
          <H2>Heures calmes et notifications</H2>
          <div className="flex flex-wrap items-end gap-2">
            <Field className="min-w-36">
              <FieldLabel htmlFor="settings-quiet-start">Début des heures calmes (HH:MM, Europe/Paris)</FieldLabel>
              <Input id="settings-quiet-start" data-setting="quiet_start" value={draft.quiet_start} placeholder="22:00"
                onChange={(event: { target: { value: string } }) => update({ quiet_start: event.target.value })} />
            </Field>
            <Field className="min-w-36">
              <FieldLabel htmlFor="settings-quiet-end">Fin des heures calmes (HH:MM, Europe/Paris)</FieldLabel>
              <Input id="settings-quiet-end" data-setting="quiet_end" value={draft.quiet_end} placeholder="08:00"
                onChange={(event: { target: { value: string } }) => update({ quiet_end: event.target.value })} />
            </Field>
            <label className="flex items-center gap-2 self-end pb-2 text-sm">
              <input type="checkbox" data-setting="notify_enabled" checked={draft.notify_enabled}
                onChange={(event) => update({ notify_enabled: event.target.checked })} />
              Notifications activées
            </label>
            <Field className="min-w-32">
              <FieldLabel htmlFor="settings-max-per-hour">Notifications par heure (1 à 60)</FieldLabel>
              <Input id="settings-max-per-hour" type="number" data-setting="max_per_hour" value={draft.max_per_hour}
                onChange={(event: { target: { value: string } }) => update({ max_per_hour: event.target.value })} />
            </Field>
          </div>
          <div className="flex flex-wrap items-end gap-2">
            <Field className="min-w-64 flex-[2_1_20rem]">
              <FieldLabel htmlFor="settings-web-url">URL de l’application web (facultative)</FieldLabel>
              <Input id="settings-web-url" data-setting="web_url" value={draft.web_url} placeholder="https://assistant.example"
                onChange={(event: { target: { value: string } }) => update({ web_url: event.target.value })} />
            </Field>
            <Field className="min-w-36">
              <FieldLabel htmlFor="settings-digest-at">Heure du résumé du matin (HH:MM)</FieldLabel>
              <Input id="settings-digest-at" data-setting="digest_at" value={draft.digest_at} placeholder="08:00"
                disabled={draft.digest_off}
                onChange={(event: { target: { value: string } }) => update({ digest_at: event.target.value })} />
            </Field>
            <label className="flex items-center gap-2 self-end pb-2 text-sm">
              <input type="checkbox" data-setting="digest_off" checked={draft.digest_off}
                onChange={(event) => update({ digest_off: event.target.checked })} />
              Pas de résumé du matin
            </label>
          </div>
          <p className="m-0 text-meta text-muted-foreground">
            Pendant les heures calmes, un message automatique part tout de suite sans son ; un message du propriétaire n’est jamais
            retardé.
          </p>
        </div>
      )}
      <div className="flex flex-col gap-3 rounded-xl border bg-card px-4 py-3">
        <H2>Limites des tâches automatiques</H2>
        <div className="flex flex-wrap items-end gap-2">
          <Field className="min-w-40">
            <FieldLabel htmlFor="settings-auto-per-persona">Par persona à la fois (1 à 100)</FieldLabel>
            <Input id="settings-auto-per-persona" type="number" data-setting="auto_per_persona" value={draft.auto_per_persona}
              onChange={(event: { target: { value: string } }) => update({ auto_per_persona: event.target.value })} />
          </Field>
          <Field className="min-w-40">
            <FieldLabel htmlFor="settings-auto-total">Au total à la fois (1 à 100)</FieldLabel>
            <Input id="settings-auto-total" type="number" data-setting="auto_total" value={draft.auto_total}
              onChange={(event: { target: { value: string } }) => update({ auto_total: event.target.value })} />
          </Field>
          <Field className="min-w-44">
            <FieldLabel htmlFor="settings-auto-per-hour">Par persona et par heure (1 à 100)</FieldLabel>
            <Input id="settings-auto-per-hour" type="number" data-setting="auto_per_hour" value={draft.auto_per_hour}
              onChange={(event: { target: { value: string } }) => update({ auto_per_hour: event.target.value })} />
          </Field>
        </div>
        <p className="m-0 text-meta text-muted-foreground">
          Ces bornes limitent les démarrages automatiques des personas dont le réglage est activé dans leur définition.
        </p>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <Button size="sm" disabled={busy} data-action="save-settings" onClick={() => void save()}>
          <CheckIcon aria-hidden />Enregistrer les réglages
        </Button>
        <span className="text-meta text-muted-foreground">Révision {settings.revision}</span>
      </div>
      {applies === "restart" && (
        <p className="m-0 text-meta" data-applies="restart">Le changement sera appliqué au prochain démarrage de l’assistant.</p>
      )}
      {applies === "now" && (
        <p className="m-0 text-meta" data-applies="now">Appliqué immédiatement.</p>
      )}
    </section>
  )
}

function Diagnostics({ providers, aliases, onSignedOut }: { providers: ProviderDraft[]; aliases: string[]; onSignedOut: () => void }) {
  const [busy, setBusy] = useState(false)
  const [note, setNote] = useState<Note | null>(null)
  const [tests, setTests] = useState<Record<string, AdminConnectionTest>>({})
  const [usage, setUsage] = useState<AdminModelUsage | null>(null)
  // Which model's dependencies are read: a removal concern is about one alias, never about a
  // connection in general.
  const [chosen, setChosen] = useState(aliases[0] ?? "")

  const stored = providers.filter((provider) => provider.id.trim())

  const probeAll = async () => {
    setBusy(true)
    setNote(null)
    try {
      const results: Record<string, AdminConnectionTest> = {}
      for (const provider of stored) results[provider.id.trim()] = await testConnection(provider.id.trim())
      setTests(results)
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      setNote({ tone: "bad", text: refusal(error) })
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="flex flex-col gap-4">
      <StatusLine note={note} />
      <Button size="sm" variant="outline" disabled={busy || stored.length === 0} data-action="probe-all" onClick={() => void probeAll()}>
        <PlugsConnectedIcon aria-hidden />{busy ? "Test…" : "Tester toutes les connexions"}
      </Button>
      {stored.length === 0
        ? <Callout tone="muted" title="Aucune connexion">Ajoutez un fournisseur pour le tester ici.</Callout>
        : (
          <div className="flex flex-col gap-2">
            {stored.map((provider) => {
              const test = tests[provider.id.trim()]
              return (
                <div key={provider.id} data-diagnostic={provider.id} className="flex flex-wrap items-center gap-2 rounded-lg border bg-card px-3 py-2">
                  <span className="font-medium">{provider.label ?? provider.id}</span>
                  <Pill tone={!test ? "muted" : test.ok ? "ok" : "bad"}>
                    {!test ? "non testée" : test.ok ? `${test.elapsed_ms} ms · ${test.models ?? 0} modèles` : "en échec"}
                  </Pill>
                  {test?.error && <span className="text-meta text-destructive [overflow-wrap:anywhere]">{test.error}</span>}
                </div>
              )
            })}
          </div>
        )}
      <section data-section="admin-usage" className="flex flex-col gap-2 rounded-xl border bg-card px-4 py-3">
        <H2>Dépendances d’un modèle</H2>
        <p className="m-0 text-meta text-muted-foreground">Avant de retirer un modèle, lisez qui le nomme : un rôle, un persona ou un workflow approuvé.</p>
        {aliases.length > 0 ? (
          <div className="flex flex-wrap items-end gap-2">
            <Field className="min-w-56 flex-1">
              <FieldLabel htmlFor="admin-usage-alias">Modèle</FieldLabel>
              <select id="admin-usage-alias" className="h-9 rounded-md border bg-background px-2 text-sm"
                value={chosen} onChange={(event) => setChosen(event.target.value)}>
                {aliases.map((alias) => <option key={alias} value={alias}>{alias}</option>)}
              </select>
            </Field>
            <Button size="sm" variant="outline" disabled={busy || !chosen} data-action="check-usage"
              onClick={() => {
                void modelUsage(chosen).then(setUsage).catch((error: unknown) => {
                  if (error instanceof EngineError && error.status === 401) onSignedOut()
                  else setNote({ tone: "bad", text: refusal(error) })
                })
              }}>
              <WarningCircleIcon aria-hidden />Lire ses dépendances
            </Button>
          </div>
        ) : (
          <p className="m-0 text-meta text-muted-foreground">Aucun modèle activé : déclarez-en un pour lire ses dépendances.</p>
        )}
        {usage && (
          <Facts rows={[
            ["Modèle", <code key="alias" className="font-mono">{usage.alias}</code>],
            ["Rôles", usage.roles.length ? usage.roles.map(roleLabel).join(", ") : "aucun"],
            ["Personas", usage.personas.length ? usage.personas.join(", ") : "aucun"],
            ["Workflows", usage.workflows.length ? usage.workflows.join(", ") : "aucun"],
            ["Conversations", String(usage.conversations)],
          ]} />
        )}
      </section>
      <Callout tone="muted" title="Ce que la page ne fait pas">
        Aucun test ne déclenche d’inférence facturée : seule la liste des modèles est demandée. Les quotas ne sont
        affichés que si un fournisseur les annonce.
      </Callout>
    </div>
  )
}

