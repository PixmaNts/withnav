import { useCallback, useEffect, useMemo, useState } from "react"
import { ArrowClockwiseIcon, CheckIcon, CopySimpleIcon, KeyIcon, PlugsConnectedIcon, PlusIcon, TrashIcon, WarningCircleIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { Callout, Facts, H1, H2, Loading, Pill, StatusLine, plural } from "../ui"
import type { Note } from "../store"
import { EngineError } from "./api"
import {
  clearAdminKey, discoverModels, getAdmin, modelUsage, storeAdminKey, testConnection, writeAssignments, writeCatalogue,
  type AdminAssignment, type AdminConnectionTest, type AdminDiscoveredModel, type AdminDiscovery, type AdminModel, type AdminModelUsage, type AdminProvider, type AdminState, type AssignmentsDocument, type CatalogueDocument, type ModelDraft, type ProviderDraft,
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
  if (e.code === "redirect_unconfirmed") return "Une clé est déjà enregistrée pour cette connexion et l’adresse change : cochez la confirmation avant d’enregistrer, pour consentir à ce que cette clé serve la nouvelle adresse."
  if (e.status === 422) {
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

/** The document a state becomes when it is written again unchanged. */
function catalogueOf(state: AdminState, providers: ProviderDraft[], models: ModelDraft[]): CatalogueDocument {
  const catalogue: CatalogueDocument["providers"] = {}
  for (const draft of providers) {
    if (!draft.id.trim()) continue
    catalogue[draft.id.trim()] = providerOf(draft)
  }
  return {
    version: 1,
    providers: catalogue,
    models: models.filter((model) => model.provider.trim() && model.model.trim()),
  }
}

function assignmentsOf(state: AdminState, agents: AdminAssignment[], layers: AdminAssignment[], defaultAgent: string): AssignmentsDocument {
  const document: AssignmentsDocument = { version: 1, default_agent: defaultAgent, agents: {}, layers: {} }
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
  const [busy, setBusy] = useState(false)
  // The owner's explicit consent to move a stored key to another address: shown by the card that
  // needs it, sent with the save, and cleared whenever the state is read again.
  const [redirectConfirmed, setRedirectConfirmed] = useState(false)

  const adopt = useCallback((state: AdminState) => {
    setLoad({ status: "ready", state })
    setProviders(state.providers.map(draftOf))
    setModels(state.models.map(modelDraftOf))
    setAgents(state.agents)
    setLayers(state.layers)
    setDefaultAgent(state.default_agent)
    setRedirectConfirmed(false)
  }, [])

  const read = useCallback(async () => {
    setLoad({ status: "loading" })
    try {
      adopt(await getAdmin())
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
    setBusy(true)
    setNote(null)
    try {
      const next = await writeCatalogue(state.revision, catalogueOf(state, providers, models), redirectConfirmed)
      adopt(next)
      setNote({ tone: "ok", text: "Enregistré : les fichiers du service sont à jour, la prochaine session et le prochain run en tiennent compte." })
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

  const saveAssignments = async () => {
    if (!state) return
    setBusy(true)
    setNote(null)
    try {
      const next = await writeAssignments(state.revision, assignmentsOf(state, agents, layers, defaultAgent))
      adopt(next)
      setNote({ tone: "ok", text: "Affectations enregistrées : les prochaines conversations et les prochains runs les utilisent." })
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

      <Tabs value={tab} onValueChange={(value: string | null) => setTab(value ?? "providers")}>
        <TabsList>
          <TabsTrigger value="providers">Fournisseurs</TabsTrigger>
          <TabsTrigger value="models">Modèles</TabsTrigger>
          <TabsTrigger value="assignments">Affectations</TabsTrigger>
          <TabsTrigger value="diagnostics">Diagnostic</TabsTrigger>
        </TabsList>

        <TabsContent value="providers" className="flex flex-col gap-4 pt-4">
          <ProviderList
            providers={providers} models={models} busy={busy} onSignedOut={onSignedOut}
            replace={setProviders} replaceModels={setModels} note={setNote} revision={state.revision}
            onSaved={adopt} savedState={state} redirectConfirmed={redirectConfirmed}
            confirmRedirect={setRedirectConfirmed}
          />
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" variant="outline" data-action="add-provider" disabled={busy}
              onClick={() => setProviders([...providers, { id: "", base_url: "", connect_timeout_ms: 5000, request_timeout_ms: 600000, enabled: true }])}>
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
          <ModelList models={models} providers={providers} replace={setModels} />
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" variant="outline" data-action="add-model" disabled={busy || providers.length === 0}
              onClick={() => setModels([...models, { provider: providers[0]?.id.trim() ?? "", model: "", api: "chat", supports_tools: false, enabled: true }])}>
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
            agents={agents} layers={layers} aliases={aliases} defaultAgent={defaultAgent}
            replaceAgents={setAgents} replaceLayers={setLayers} replaceDefault={setDefaultAgent}
          />
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" data-action="save-assignments" disabled={busy} onClick={() => void saveAssignments()}>
              <CheckIcon aria-hidden />Enregistrer les affectations
            </Button>
          </div>
          <Callout tone="muted" title="Héritage">
            Une conversation garde le modèle qu’elle a choisi ; sinon le persona, puis le rôle, puis le rôle par défaut.
            Un workflow garde le modèle de décision de la version approuvée : changer la couche Décision ne modifie pas les
            workflows existants.
          </Callout>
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

function ProviderList({ providers, models, busy, replace, replaceModels, note, revision, onSaved, savedState, onSignedOut, redirectConfirmed, confirmRedirect }: {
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
          redirectConfirmed={redirectConfirmed} confirmRedirect={confirmRedirect}
        />
      ))}
    </div>
  )
}

function ProviderCard({ provider, index, providers, models, busy, replace, replaceModels, note, revision, onSaved, saved, onSignedOut, redirectConfirmed, confirmRedirect }: {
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
}) {
  const [key, setKey] = useState("")
  const [storing, setStoring] = useState(false)
  const [found, setFound] = useState<AdminDiscovery | null>(null)
  const [tested, setTested] = useState<AdminConnectionTest | null>(null)
  const [probing, setProbing] = useState(false)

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

  // Importing keeps every declared model and adds the announced ones that are missing.
  const importFound = () => {
    if (!found) return
    const known = new Set(models.filter((model) => model.provider === provider.id.trim()).map((model) => model.model))
    const added: ModelDraft[] = found.models
      .filter((model) => !known.has(model.id))
      .map((model: AdminDiscoveredModel) => ({
        provider: provider.id.trim(), model: model.id, api: "chat",
        context_window: model.context_window, max_output_tokens: model.max_output_tokens,
        supports_tools: model.supports_tools, enabled: true,
      }))
    if (added.length === 0) {
      note({ tone: "ok", text: "Tous les modèles annoncés sont déjà déclarés." })
      return
    }
    // The same array the model list renders, so the additions are visible in the other tab.
    replaceModels([...models, ...added])
    note({ tone: "ok", text: `${added.length} modèle(s) ajouté(s) au brouillon : enregistrez pour les retenir.` })
  }

  const credential = CREDENTIAL[saved?.credential ?? "missing"] ?? CREDENTIAL.missing

  return (
    <section data-provider={provider.id || `nouveau-${index}`} className="flex flex-col gap-3 rounded-xl border bg-card px-4 py-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="m-0 font-heading text-lead font-semibold [overflow-wrap:anywhere]">{provider.label?.trim() || provider.id.trim() || "Nouveau fournisseur"}</h3>
        <Pill tone={credential.tone} data-credential={saved?.credential ?? "missing"}>{credential.label}</Pill>
      </div>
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
          <Input id={`provider-env-${index}`} value={provider.api_key_env ?? ""} placeholder="ASSISTANT_KEY"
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
      </div>
      {tested && (
        <p className="m-0 text-meta" data-connection-test={tested.ok ? "ok" : "failed"}>
          {tested.ok
            ? `Connexion établie en ${tested.elapsed_ms} ms, ${tested.models ?? 0} modèle(s) annoncé(s).`
            : `Connexion refusée : ${tested.error ?? "pas de réponse"}.`}
        </p>
      )}
      {found && found.models.length > 0 && (
        <div className="flex flex-col gap-1">
          <p className="m-0 text-meta text-muted-foreground">
            {plural(found.models.length, "modèle annoncé", "modèles annoncés")}, dont {found.models.filter((model) => model.declared).length} déjà déclaré(s).
          </p>
          <div className="flex flex-wrap gap-1">
            {found.models.slice(0, 24).map((model) => (
              <Pill key={model.id} tone={model.declared ? "ok" : "muted"} data-announced={model.id}>{model.id}</Pill>
            ))}
          </div>
          <Button size="sm" variant="outline" disabled={busy} data-action="import-models" onClick={importFound}>
            <CopySimpleIcon aria-hidden />Ajouter les modèles non déclarés
          </Button>
        </div>
      )}
      {saved?.credential === "stored" && provider.base_url.trim() !== saved.base_url && (
        <Callout tone="warn" title="L’adresse change alors qu’une clé est enregistrée">
          <p className="m-0">
            La clé déjà enregistrée servirait la nouvelle adresse. L’enregistrement sera refusé tant que vous ne
            consentez pas explicitement à ce changement.
          </p>
          <label className="mt-2 flex items-center gap-2 text-sm">
            <input type="checkbox" data-confirm-redirect checked={redirectConfirmed}
              onChange={(event) => confirmRedirect(event.target.checked)} />
            Je consens à ce que la clé enregistrée serve cette nouvelle adresse.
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

function ModelList({ models, providers, replace }: { models: ModelDraft[]; providers: ProviderDraft[]; replace: (next: ModelDraft[]) => void }) {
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

function AssignmentList({ agents, layers, aliases, defaultAgent, replaceAgents, replaceLayers, replaceDefault }: {
  agents: AdminAssignment[]
  layers: AdminAssignment[]
  aliases: string[]
  defaultAgent: string
  replaceAgents: (next: AdminAssignment[]) => void
  replaceLayers: (next: AdminAssignment[]) => void
  replaceDefault: (next: string) => void
}) {
  const used = useMemo(() => new Set([...agents, ...layers].map((assignment) => assignment.model)), [agents, layers])
  return (
    <div className="flex flex-col gap-4">
      <section data-section="admin-layers" className="flex flex-col gap-2 rounded-xl border bg-card px-4 py-3">
        <H2>Couches</H2>
        <p className="m-0 text-meta text-muted-foreground">La couche Décision est le modèle typé des étapes <code className="font-mono">decide</code> ; elle n’est jamais un modèle de conversation.</p>
        {layers.map((layer, index) => (
          <div key={layer.role} data-layer={layer.role} className="flex flex-wrap items-end gap-2">
            <p className="m-0 min-w-36 pb-2 font-medium">{roleLabel(layer.role)}</p>
            <Field className="min-w-56 flex-1">
              <FieldLabel htmlFor={`layer-model-${index}`}>Modèle de la couche {roleLabel(layer.role)}</FieldLabel>
              <select id={`layer-model-${index}`} className="h-9 rounded-md border bg-background px-2 text-sm" value={layer.model}
                onChange={(event) => replaceLayers(layers.map((entry, at) => (at === index ? { ...entry, model: event.target.value } : entry)))}>
                {!aliases.includes(layer.model) && <option value={layer.model}>{layer.model} (indisponible)</option>}
                {aliases.map((alias) => <option key={alias} value={alias}>{alias}</option>)}
              </select>
            </Field>
          </div>
        ))}
        <div className="flex flex-wrap gap-2">
          {["reflex", "instinct", "metacognition"].filter((role) => !layers.some((layer) => layer.role === role)).map((role) => (
            <Button key={role} size="sm" variant="outline"
              onClick={() => replaceLayers([...layers, { role, model: aliases[0] ?? "" }])}>
              <PlusIcon aria-hidden />{roleLabel(role)}
            </Button>
          ))}
        </div>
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
          </div>
        ))}
        <p className="m-0 text-meta text-muted-foreground">
          {plural(used.size, "modèle utilisé par les affectations", "modèles utilisés par les affectations")}. Les personas
          choisissent le leur dans leur définition ; leurs conversations gardent celui qu’elles ont déjà.
        </p>
      </section>
    </div>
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

