import { useRef, useState } from "react"
import { CaretRightIcon, CopySimpleIcon, KeyIcon, MinusIcon, PlugIcon, PlugsConnectedIcon, PlusIcon, SpinnerGapIcon, TrashIcon, CheckIcon, XIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import { Callout, Pill, plural } from "../../ui"
import { EngineError } from "../api"
import {
  clearAdminKey, discoverModels, getAdmin, getPresets, storeAdminKey, testConnection,
  type AdminConnectionTest, type AdminPreset, type AdminDiscoveredModel, type AdminDiscovery, type AdminProvider, type AdminState, type ModelDraft, type ProviderDraft,
} from "../admin-api"
import { HeadersEditor } from "./headers"
import { FoldSummary, EmptyState, FieldError, Hint, PageHead, SELECT, type Notify } from "./parts"
import { testFailureFr, lacksKey, CREDENTIAL, MAX_MODELS, consumerOf, declareDiscovered, explain, redirectsCredential } from "./shared"

/** The last connection test run from this page, with when it ran. Never kept across a reload: it is an observation. */
export type TestRun = { result: AdminConnectionTest; at: number }

const ago = (at: number) => {
  const seconds = Math.max(0, Math.round((Date.now() - at) / 1000))
  if (seconds < 60) return "à l’instant"
  const minutes = Math.round(seconds / 60)
  if (minutes < 60) return `il y a ${minutes} min`
  return `il y a ${Math.round(minutes / 60)} h`
}

/** The path under which the engine reports a problem of one connection's field. */
export const providerFieldPath = (id: string, field: string) => `/providers/${id.trim()}/${field}`

export type ProvidersProps = {
  providers: ProviderDraft[]
  models: ModelDraft[]
  state: AdminState
  busy: boolean
  open: number | null
  setOpen: (index: number | null) => void
  replace: (next: ProviderDraft[]) => void
  replaceModels: (next: ModelDraft[]) => void
  notify: Notify
  onSignedOut: () => void
  onCredentials: (state: AdminState) => void
  tests: Record<string, TestRun>
  testing: Record<string, boolean>
  runTest: (id: string) => void
  recordTest: (id: string, result: AdminConnectionTest) => void
  redirectConfirmed: boolean
  confirmRedirect: (next: boolean) => void
  problems: Record<number, string>
  fieldErrors: Record<string, string>
  showModels: (providerId: string) => void
  /** Adds this connection to the draft and opens its editor. */
  onAdd: (draft: ProviderDraft) => void
}

export const BLANK: ProviderDraft = { id: "", base_url: "", connect_timeout_ms: 5000, request_timeout_ms: 600000, enabled: true }

export const PROTOCOL: Record<string, string> = { anthropic: "Anthropic", gemini: "Gemini" }

/** The draft a preset fills in: its address and key variable, its proxy flag, and the catalogue format when it has one. `custom` stays blank. */
export function draftOfPreset(preset: AdminPreset, taken: ReadonlySet<string>): ProviderDraft {
  if (preset.id === "custom") return { ...BLANK }
  let id = preset.id
  for (let n = 2; taken.has(id); n += 1) id = `${preset.id}-${n}`
  return {
    ...BLANK, id, label: preset.label, base_url: preset.base_url,
    api_key_env: preset.api_key_env || undefined,
    // A preset names a catalogue format only when the runtime reads it, so what it names is sent as it is.
    catalog_format: preset.catalog_format === "omniroute" ? "omniroute" : undefined,
    proxy: preset.proxy ? true : undefined,
  }
}

type Picker = { status: "loading" | "ready" | "failed"; presets: AdminPreset[] }

export function ProvidersScreen(props: ProvidersProps) {
  const { providers, onSignedOut } = props
  const [picker, setPicker] = useState<Picker | null>(null)
  const presets = useRef<AdminPreset[] | null>(null)

  const onAdd = async () => {
    setPicker({ status: presets.current ? "ready" : "loading", presets: presets.current ?? [] })
    if (presets.current) return
    try {
      presets.current = await getPresets()
      setPicker((current) => current && { status: "ready", presets: presets.current ?? [] })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) onSignedOut()
      else setPicker((current) => current && { status: "failed", presets: [] })
    }
  }
  const add = (draft: ProviderDraft) => {
    setPicker(null)
    // A connection added here starts with no header. Saying so keeps one removed and added again under the
    // same identifier from getting its old headers back, unseen.
    props.onAdd({ ...draft, headers: {} })
  }
  return (
    <div className="flex flex-col gap-4" data-screen-panel="providers">
      <PageHead title="Fournisseurs"
        sub="Les connexions aux API de modèles. Une clé est écrite une fois dans le fichier privé du foyer, jamais dans la configuration, et n’est jamais réaffichée."
        action={<Button size="sm" data-action="add-provider" disabled={props.busy} onClick={() => void onAdd()}><PlusIcon aria-hidden />Ajouter un fournisseur</Button>} />
      {picker && (
        <section aria-label="Choisir un fournisseur" data-section="provider-presets" className="flex flex-col gap-3 rounded-xl border bg-card p-4">
          <div className="flex flex-wrap items-start gap-2">
            <div className="min-w-0 flex-[1_1_16rem]">
              <h2 className="m-0 text-lead font-semibold">Ajouter un fournisseur</h2>
              <p className="m-0 text-meta text-muted-foreground">
                Partez d’un modèle de configuration : l’adresse et le nom de la variable de clé sont préremplis, vous pourrez tout modifier.
                Bosco parle le protocole compatible OpenAI ; un modèle de configuration ne lui en apprend pas d’autre.
              </p>
            </div>
            <Button size="sm" variant="ghost" onClick={() => setPicker(null)}>Annuler</Button>
          </div>
          {picker.status === "loading" && <p className="m-0 text-muted-foreground" role="status">Lecture des modèles de configuration…</p>}
          {picker.status === "failed" && (
            <div className="flex flex-wrap items-center gap-2">
              <p className="m-0 min-w-0 flex-[1_1_16rem] text-muted-foreground">Les modèles de configuration n’ont pas pu être lus. Vous pouvez remplir le formulaire à la main.</p>
              <Button size="sm" variant="outline" onClick={() => add({ ...BLANK })}>Formulaire vide</Button>
            </div>
          )}
          {picker.status === "ready" && (
            <ul className="m-0 grid list-none grid-cols-[minmax(0,1fr)] gap-2 p-0 @lg:grid-cols-[repeat(2,minmax(0,1fr))]">
              {picker.presets.map((preset) => (
                <li key={preset.id} className="min-w-0">
                  <button type="button" data-preset={preset.id} onClick={() => add(draftOfPreset(preset, new Set(providers.map((provider) => provider.id.trim()))))}
                    className="flex h-full w-full min-w-0 cursor-pointer flex-col items-start gap-1 rounded-lg border bg-background p-3 text-left hover:bg-tint">
                    <span className="font-medium">{preset.label}</span>
                    <span className="max-w-full font-mono text-meta text-muted-foreground [overflow-wrap:anywhere]">{preset.base_url || "adresse à saisir"}</span>
                    {preset.proxy && <Pill>Proxy</Pill>}
                    {preset.protocol !== "openai" && (
                      <Pill tone="warn">Protocole natif {PROTOCOL[preset.protocol] ?? preset.protocol}</Pill>
                    )}
                  </button>
                </li>
              ))}
            </ul>
          )}
        </section>
      )}
      {providers.length === 0 ? (
        <EmptyState icon={<PlugIcon aria-hidden />} title="Aucun fournisseur"
          actions={<Button size="sm" disabled={props.busy} onClick={() => void onAdd()}><PlusIcon aria-hidden />Ajouter un fournisseur</Button>}>
          Bosco ne peut parler à aucun modèle. Ajoutez une connexion : son URL, sa clé, puis ses modèles.
        </EmptyState>
      ) : (
        <div className="grid grid-cols-[minmax(0,1fr)] gap-3 @3xl:grid-cols-[repeat(auto-fill,minmax(19rem,1fr))]">
          {providers.map((provider, index) => <ProviderCard key={index} index={index} provider={provider} {...props} />)}
        </div>
      )}
      <Hint>
        Une URL personnalisée suffit pour un proxy : OmniRoute, OpenRouter, un serveur local. Un test ne déclenche aucune
        inférence facturée : seule la liste des modèles est demandée. Rien n’est substitué automatiquement si un modèle est indisponible.
      </Hint>
    </div>
  )
}

function ProviderCard({ index, provider, ...props }: ProvidersProps & { index: number; provider: ProviderDraft }) {
  const { providers, models, state, busy, open, setOpen, replace, replaceModels, notify, tests, testing, runTest, problems, fieldErrors } = props
  const saved = state.providers.find((entry) => entry.id === provider.id)
  const id = provider.id.trim()
  const name = provider.label?.trim() || id || "Nouveau fournisseur"
  const declared = id ? models.filter((model) => model.provider.trim() === id).length : 0
  const credential = saved && saved.credential === "missing" && !lacksKey(saved)
    ? { label: "Sans clé", tone: "muted" as const }
    : CREDENTIAL[saved?.credential ?? "missing"] ?? CREDENTIAL.missing
  const problem = problems[index]
  const fieldProblem = Object.keys(fieldErrors).some((path) => path.startsWith(`/providers/${id}/`))
  // A connection with a problem stays open: the message sits beside the field to fix, so it is never hidden behind a closed card.
  const expanded = open === index || problem !== undefined || fieldProblem
  const run = tests[id]
  const running = testing[id] === true

  const update = (patch: Partial<ProviderDraft>) => replace(providers.map((entry, at) => (at === index ? { ...entry, ...patch } : entry)))

  const toggle = (enabled: boolean) => {
    update({ enabled })
    if (!enabled && declared > 0) notify({ tone: "warn", text: `${name} désactivé : ${declared === 1 ? "son modèle reste sélectionné" : `ses ${declared} modèles restent sélectionnés`}, leurs appels échoueront.` })
  }

  return (
    <article data-provider={provider.id || `nouveau-${index}`} data-off={provider.enabled ? undefined : "true"}
      className={cn("flex min-w-0 flex-col gap-2.5 rounded-xl border bg-card p-3.5", expanded && "@3xl:col-span-full", !provider.enabled && "bg-card/60")}>
      <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
        <h3 className="m-0 min-w-0 flex-[1_1_8rem] truncate font-heading text-lead font-semibold" title={name}>{name}</h3>
        <Pill>Compatible OpenAI</Pill>
        {provider.catalog_format === "omniroute" && <Pill>Catalogue OmniRoute</Pill>}
        <Switch checked={provider.enabled} onCheckedChange={(on) => toggle(on === true)} aria-label={`Fournisseur ${name} activé`} data-action="toggle-provider" />
      </div>
      <p className="m-0 truncate font-mono text-meta text-muted-foreground" title={provider.base_url}>{provider.base_url || "URL à renseigner"}</p>
      <div className="flex flex-wrap items-center gap-1.5">
        <Pill tone={credential.tone} data-credential={saved?.credential ?? "missing"}>{credential.label}</Pill>
        <Pill data-models-count>{declared === 0 ? "Aucun modèle" : plural(declared, "modèle", "modèles")}</Pill>
        {!provider.enabled && <Pill>Désactivé</Pill>}
      </div>
      <div className={cn("flex min-w-0 items-center gap-2 rounded-md bg-muted px-2.5 py-1.5 text-meta", run && !run.result.ok && "bg-destructive/8")}
        data-connection-test={running ? "running" : !run ? "none" : run.result.ok ? "ok" : "failed"}>
        {running ? <><SpinnerGapIcon aria-hidden className="size-3.5 animate-spin text-accent-text motion-reduce:animate-none" /><span>Test en cours…</span></>
          : !run ? <><MinusIcon aria-hidden className="size-3.5 text-muted-foreground" /><span className="text-muted-foreground">Jamais testé</span></>
          : run.result.ok ? <><CheckIcon aria-hidden className="size-3.5 text-ok" /><span className="font-mono">OK · {run.result.elapsed_ms} ms</span><span className="ml-auto whitespace-nowrap text-muted-foreground">{ago(run.at)}</span></>
          : <><XIcon aria-hidden className="size-3.5 text-destructive" /><span className="min-w-0 text-destructive" title={run.result.error}>{testFailureFr(run.result, saved?.credential === "missing" ? "field" : "sent")}</span><span className="ml-auto whitespace-nowrap text-muted-foreground">{ago(run.at)}</span></>}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <Button size="sm" variant="outline" disabled={busy || running || !id} data-action="test-provider" onClick={() => runTest(id)}>
          <PlugsConnectedIcon aria-hidden />Tester
        </Button>
        <Button size="sm" variant="outline" disabled={!id} data-action="provider-models" onClick={() => props.showModels(id)}>Modèles</Button>
        <Button size="sm" variant="ghost" className="ml-auto" aria-expanded={expanded} disabled={problem !== undefined || fieldProblem} data-action="edit-provider"
          onClick={() => setOpen(open === index ? null : index)}>
          {expanded ? "Fermer" : "Modifier"}<CaretRightIcon aria-hidden className={cn("transition-transform motion-reduce:transition-none", expanded && "rotate-90")} />
        </Button>
      </div>
      {expanded && (
        <ProviderEditor index={index} provider={provider} saved={saved} name={name} declared={declared}
          problem={problem} urlError={fieldErrors[providerFieldPath(provider.id, "base_url")]} envError={fieldErrors[providerFieldPath(provider.id, "api_key_env")]}
          update={update} {...props} />
      )}
    </article>
  )
}

function ProviderEditor({ index, provider, saved, name, declared, problem, urlError, envError, update, ...props }: ProvidersProps & {
  index: number
  provider: ProviderDraft
  saved?: AdminProvider
  name: string
  declared: number
  problem?: string
  urlError?: string
  envError?: string
  update: (patch: Partial<ProviderDraft>) => void
}) {
  const { providers, models, state, busy, replace, replaceModels, notify, onSignedOut, onCredentials, recordTest, redirectConfirmed, confirmRedirect, setOpen } = props
  const [key, setKey] = useState("")
  const [storing, setStoring] = useState(false)
  const [found, setFound] = useState<AdminDiscovery | null>(null)
  const [probing, setProbing] = useState(false)
  const [filter, setFilter] = useState("")
  // The announced ids the owner ticked for import; nothing is added unless it is in here.
  const [selected, setSelected] = useState<Set<string>>(new Set())
  const [removing, setRemoving] = useState(false)
  const id = provider.id.trim()

  const store = async () => {
    if (!key.trim()) {
      notify({ tone: "bad", text: "Saisissez une clé avant de l’enregistrer." })
      return
    }
    setStoring(true)
    notify(null)
    try {
      const stored = await storeAdminKey(id, key)
      setKey("")
      notify({ tone: "ok", text: stored.replaced ? "Clé remplacée." : "Clé enregistrée : elle ne sera plus jamais affichée." })
      // The state carries the new credential, so the page refreshes rather than guessing it.
      onCredentials(await getAdmin())
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      notify({ tone: "bad", text: explain(error).text })
    } finally {
      setStoring(false)
    }
  }

  const clear = async () => {
    setStoring(true)
    notify(null)
    try {
      await clearAdminKey(id)
      notify({ tone: "ok", text: "Clé oubliée. La variable d’environnement que la connexion nomme reste utilisable." })
      onCredentials(await getAdmin())
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      notify({ tone: "bad", text: explain(error).text })
    } finally {
      setStoring(false)
    }
  }

  const probe = async () => {
    setProbing(true)
    notify(null)
    try {
      recordTest(id, await testConnection(id))
      setFound(await discoverModels(id))
      setSelected(new Set())
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      setFound(null)
      notify({ tone: "bad", text: explain(error).text })
    } finally {
      setProbing(false)
    }
  }

  // An announced model is declared when the provider says so or when the draft already holds it.
  const known = new Set(models.filter((model) => model.provider.trim() === id).map((model) => model.model.trim()))
  const isDeclared = (model: AdminDiscoveredModel) => model.declared || known.has(model.id)
  const needle = filter.trim().toLowerCase()
  const visible = (found?.models ?? []).filter((model) => !needle || model.id.toLowerCase().includes(needle))
  const pickable = visible.filter((model) => !isDeclared(model))
  // Only ids still announced and not yet declared count, so a stale tick never adds anything.
  const chosen = (found?.models ?? []).filter((model) => selected.has(model.id) && !isDeclared(model))
  const overCapacity = models.length + chosen.length > MAX_MODELS

  const toggle = (modelId: string, on: boolean) => setSelected((current) => {
    const next = new Set(current)
    if (on) next.add(modelId)
    else next.delete(modelId)
    return next
  })

  // Importing keeps every declared model and adds only the announced ones the owner selected.
  const importSelected = () => {
    if (chosen.length === 0) return
    if (overCapacity) {
      notify({ tone: "bad", text: `Cet ajout dépasserait la limite de ${MAX_MODELS} modèles (${models.length} déclarés, ${chosen.length} sélectionnés) : désélectionnez-en ou retirez des modèles. Rien n’a été ajouté.` })
      return
    }
    const added: ModelDraft[] = chosen.map((model: AdminDiscoveredModel) => declareDiscovered(id, model))
    // The same array the model list renders, so the additions are visible on the Modèles screen.
    replaceModels([...models, ...added])
    setSelected(new Set())
    notify({ tone: "ok", text: `${added.length} modèle(s) ajouté(s) au brouillon : enregistrez pour les retenir.` })
  }

  // What stops the removal: models of this connection that a role, a persona or a workflow still names, as the
  // service read them. The engine refuses such a save too; saying it here names who to reassign first.
  const blockers = state.models
    .filter((model) => model.provider === saved?.id && model.used_by.length > 0)
    .map((model) => ({ alias: model.alias, users: model.used_by.map((entry) => consumerOf(entry).label) }))

  const remove = () => {
    replace(providers.filter((_, at) => at !== index))
    if (id) replaceModels(models.filter((model) => model.provider.trim() !== id))
    setOpen(null)
    notify({ tone: "ok", text: `${name} retiré du brouillon avec ses modèles : enregistrez pour le retenir.` })
  }

  const idErrorId = `provider-id-error-${index}`
  const urlErrorId = `provider-url-error-${index}`
  const envErrorId = `provider-env-error-${index}`
  return (
    <div className="flex flex-col gap-3 border-t pt-3" data-section="provider-editor">
      <div className="flex flex-wrap items-start gap-2.5">
        <Field className="min-w-40 flex-1">
          <FieldLabel htmlFor={`provider-label-${index}`}>Nom affiché</FieldLabel>
          <Input id={`provider-label-${index}`} value={provider.label ?? ""} placeholder="OmniRoute du homelab" data-provider-label
            onChange={(event: { target: { value: string } }) => update({ label: event.target.value })} />
        </Field>
        <Field className="min-w-40 flex-1">
          <FieldLabel htmlFor={`provider-id-${index}`}>Identifiant</FieldLabel>
          <Input id={`provider-id-${index}`} value={provider.id} placeholder="omniroute" data-provider-id
            aria-invalid={problem ? true : undefined} aria-describedby={problem ? idErrorId : undefined}
            onChange={(event: { target: { value: string } }) => update({ id: event.target.value })} />
          {problem && <FieldError id={idErrorId}>{problem}</FieldError>}
        </Field>
        <Field className="min-w-48 flex-[2_1_20rem]">
          <FieldLabel htmlFor={`provider-url-${index}`}>URL de base</FieldLabel>
          <Input id={`provider-url-${index}`} value={provider.base_url} placeholder="https://omniroute.example/v1" data-provider-url className="font-mono"
            aria-invalid={urlError ? true : undefined} aria-describedby={urlError ? urlErrorId : undefined}
            onChange={(event: { target: { value: string } }) => update({ base_url: event.target.value })} />
          {urlError && <FieldError id={urlErrorId}>{urlError}</FieldError>}
        </Field>
      </div>
      <div className="flex flex-wrap items-end gap-2">
        <Field className="min-w-56 flex-1">
          <FieldLabel htmlFor={`provider-key-${index}`}>Clé</FieldLabel>
          <Input id={`provider-key-${index}`} type="password" value={key} autoComplete="off" data-provider-key
            placeholder={saved?.credential === "stored" ? "remplacer la clé enregistrée" : "coller la clé une fois"}
            onChange={(event: { target: { value: string } }) => setKey(event.target.value)} />
        </Field>
        <Button size="sm" variant="outline" disabled={busy || storing || !id} data-action="store-key" onClick={() => void store()}>
          <KeyIcon aria-hidden />Enregistrer la clé
        </Button>
        {saved?.credential === "stored" && (
          <Button size="sm" variant="ghost" disabled={busy || storing} data-action="clear-key" onClick={() => void clear()}>
            <TrashIcon aria-hidden />Oublier la clé
          </Button>
        )}
      </div>
      <Hint>Une clé n’est jamais réaffichée ni journalisée ; elle est écrite dans le fichier privé du foyer.</Hint>
      {redirectsCredential(provider, saved) && (
        <Callout tone="warn" title="Une clé utilisable serait envoyée ailleurs">
          <p className="m-0">
            {saved
              ? "Cette connexion a une clé utilisable (enregistrée ou dans sa variable d’environnement) ou un en-tête enregistré, et son adresse ou sa variable change : ils serviraient la nouvelle configuration."
              : "Cette nouvelle connexion nomme une variable d’environnement : si elle est définie, sa clé serait envoyée à cette adresse."}{" "}
            L’enregistrement sera refusé tant que vous ne consentez pas explicitement à ce changement.
          </p>
          <label className="mt-2 flex items-center gap-2 text-sm">
            <input type="checkbox" data-confirm-redirect checked={redirectConfirmed}
              onChange={(event) => confirmRedirect(event.target.checked)} />
            Je consens à ce que cette clé et ces en-têtes servent cette connexion telle que modifiée.
          </label>
        </Callout>
      )}
      <HeadersEditor id={`provider-header-${index}`} provider={provider} renamed={!saved} update={update} />
      <div className="flex flex-col gap-1">
        <label className="flex items-center gap-2 text-sm pointer-coarse:min-h-11">
          <input type="checkbox" checked={provider.proxy === true || provider.catalog_format === "omniroute"}
            disabled={provider.catalog_format === "omniroute"} aria-describedby={`provider-proxy-help-${index}`}
            onChange={(event) => update({ proxy: event.target.checked ? true : undefined })} />
          Cette connexion est un proxy
        </label>
        <p id={`provider-proxy-help-${index}`} className="m-0 text-meta text-muted-foreground">
          {provider.catalog_format === "omniroute"
            ? "Un catalogue OmniRoute est toujours un proxy. Changez le format sous « Avancé » pour modifier ce choix."
            : "Ses identifiants sont des alias : aucune capacité n’est devinée pour ses modèles."}
        </p>
      </div>
      <details className="border-t pt-3" data-section="provider-advanced" open={envError ? true : undefined}>
        <FoldSummary>Avancé</FoldSummary>
        <div className="flex flex-wrap items-start gap-2.5 pt-3">
          <Field className="min-w-40 flex-1">
            <FieldLabel htmlFor={`provider-env-${index}`}>Variable de repli</FieldLabel>
            <Input id={`provider-env-${index}`} data-provider-env value={provider.api_key_env ?? ""} placeholder="BOSCO_KEY" className="font-mono"
              aria-invalid={envError ? true : undefined} aria-describedby={envError ? envErrorId : undefined}
              onChange={(event: { target: { value: string } }) => update({ api_key_env: event.target.value })} />
            {envError && <FieldError id={envErrorId}>{envError}</FieldError>}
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
          <Field className="min-w-40">
            <FieldLabel htmlFor={`provider-format-${index}`}>Format du catalogue</FieldLabel>
            <select id={`provider-format-${index}`} className={SELECT}
              value={provider.catalog_format ?? ""} onChange={(event) => update({ catalog_format: event.target.value === "omniroute" ? "omniroute" : undefined })}>
              <option value="">OpenAI standard</option>
              <option value="omniroute">OmniRoute (paliers d’effort)</option>
            </select>
          </Field>
        </div>
      </details>
      <div className="flex flex-wrap items-center gap-2">
        <Button size="sm" variant="outline" disabled={busy || probing || !id} data-action="probe" onClick={() => void probe()}>
          <PlugsConnectedIcon aria-hidden />{probing ? "Test…" : "Tester et lister les modèles"}
        </Button>
        {!removing && (
          <Button size="sm" variant="ghost" className="ml-auto" disabled={busy} data-action="remove-provider" onClick={() => setRemoving(true)}>
            <TrashIcon aria-hidden />Retirer ce fournisseur
          </Button>
        )}
      </div>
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
                <label className="flex min-w-0 items-center gap-2 py-0.5 [overflow-wrap:anywhere] pointer-coarse:min-h-11">
                  <input type="checkbox" disabled={isDeclared(model)} checked={isDeclared(model) || selected.has(model.id)}
                    onChange={(event) => toggle(model.id, event.target.checked)} />
                  <span className="font-mono">{model.id}</span>
                </label>
                {isDeclared(model) && <Pill tone="ok">déclaré</Pill>}
              </li>
            ))}
          </ul>
          <p className={cn("m-0 text-meta", overCapacity ? "text-destructive" : "text-muted-foreground")} data-import-summary>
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
      {removing && blockers.length > 0 && (
        <div data-section="provider-in-use"><Callout tone="bad" title={`${name} ne peut pas être retiré : ses modèles sont utilisés`}>
          <ul className="m-0 flex list-disc flex-col gap-0.5 pl-5">
            {blockers.map((blocker) => <li key={blocker.alias}><code className="font-mono">{blocker.alias}</code> — {blocker.users.join(", ")}</li>)}
          </ul>
          <p className="m-0 mt-1">Réattribuez ces usages dans Rôles et enregistrez, puis retirez le fournisseur.</p>
          <div className="mt-2"><Button size="sm" variant="outline" data-action="cancel-remove-provider" onClick={() => setRemoving(false)}>Annuler le retrait</Button></div>
        </Callout></div>
      )}
      {removing && blockers.length === 0 && (
        <Callout tone="warn" title="Retirer ce fournisseur ?">
          <p className="m-0">
            Retirer {name} et {declared === 1 ? "son modèle" : `ses ${declared} modèles`} du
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
    </div>
  )
}
