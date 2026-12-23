import { useEffect, useState } from "react"
import { CubeIcon, PlusIcon, TrashIcon, WarningCircleIcon, XIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Seg } from "@/components/seg"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import { Facts, Pill } from "../../ui"
import { EngineError } from "../api"
import {
  modelUsage, suggestCapabilities, type AdminCapabilitySuggestion, type AdminGoneModel, type AdminModel, type AdminModelUsage, type AdminState, type CapabilityKey,
  type ModelDraft, type ProviderDraft,
} from "../admin-api"
import { personaModels } from "../conversation-client"
import { DEFAULT_PERSONA } from "../persona"
import { Discover } from "./discover"
import { VariantsEditor } from "./variants"
import { FoldSummary, Banner, ConsumerLinks, EmptyState, FieldError, Hint, PageHead, SELECT, Source, type Notify } from "./parts"
import { API_LABEL, CONTEXT_HELP, aliasFor, consumerOf, explain, providerName, roleLabel, sourceOf, thousands, withCapability } from "./shared"

export type ModelsProps = {
  models: ModelDraft[]
  providers: ProviderDraft[]
  state: AdminState
  busy: boolean
  selected: number | null
  setSelected: (index: number | null) => void
  /** The model an address opened on the size of its context: that field takes the focus, once per object. */
  sizing: { index: number } | null
  replace: (next: ModelDraft[]) => void
  problems: Record<number, string>
  filter: string
  setFilter: (providerId: string) => void
  notify: Notify
  onSignedOut: () => void
  goRoles: () => void
  goProviders: () => void
  onAdd: () => void
  /** Opens the replacement dialog of one model (the page owns it: it writes and keeps the undo). */
  onReplace: (alias: string) => void
  /** Saves the accepted change onto the last saved catalogue, so it does not wait for the save bar and carries no other pending edit. */
  acceptCapabilities: (alias: string, accepted: (entry: ModelDraft) => ModelDraft) => void
}

const PROPOSAL_LABEL: [CapabilityKey, string][] = [
  ["context_window", "Contexte"], ["max_output_tokens", "Sortie max"], ["supports_tools", "Outils"], ["images", "Images"], ["thinking", "Raisonnement"],
]

const proposed = (value: unknown) => (typeof value === "number" ? thousands(value) : typeof value === "boolean" ? (value ? "oui" : "non") : String(value))

/** Who names the model today, by the service's own account of the saved catalogue. */
const usersOf = (state: AdminState, draft: ModelDraft): { saved: AdminModel | undefined; users: string[] } => {
  const saved = state.models.find((model) => model.alias === aliasFor(draft.provider, draft.model))
  return { saved, users: saved?.used_by.map((entry) => consumerOf(entry).label) ?? [] }
}

/**
 * The saved chat models whose context size nobody states, so that no conversation can use them. The host says it: a
 * model without a size here can still get one from its provider's list at each start.
 */
function useUnsized(revision: number, onSignedOut: () => void): ReadonlySet<string> {
  const [unsized, setUnsized] = useState<ReadonlySet<string>>(new Set())
  useEffect(() => {
    let live = true
    // Without this answer the screen shows no such mark; it says nothing false.
    personaModels(DEFAULT_PERSONA, onSignedOut).then(
      (list) => { if (live) setUnsized(new Set(list.filter((entry) => entry.disabled_reason === "model context window unavailable").map((entry) => entry.name))) },
      () => {},
    )
    return () => { live = false }
  }, [revision, onSignedOut])
  return unsized
}

export function ModelsScreen(props: ModelsProps) {
  const { models, providers, state, busy, selected, setSelected, replace, problems, filter, setFilter, notify, onAdd } = props
  const current = selected !== null ? models[selected] : undefined
  const reported = useUnsized(state.revision, props.onSignedOut)
  const unsized = (model: ModelDraft) => model.api === "chat" && model.context_window === undefined && reported.has(aliasFor(model.provider, model.model))
  const [tab, setTab] = useState<"list" | "discover">("list")
  const [discoverSeen, setDiscoverSeen] = useState(false)
  // « Garder quand même » is an acknowledgement of this page only: nothing is written and a reload shows the alert again.
  const [kept, setKept] = useState<ReadonlySet<string>>(new Set())
  const goneByAlias = new Map(state.gone_models.map((entry) => [entry.alias, entry]))
  const goneUsed = state.gone_models.filter((entry) => entry.used_by.length > 0)
  const alarming = goneUsed.filter((entry) => !kept.has(entry.alias))
  const acknowledged = goneUsed.filter((entry) => kept.has(entry.alias))
  const open = (tabId: "list" | "discover") => { setTab(tabId); if (tabId === "discover") setDiscoverSeen(true) }
  // A model opened on its size shows in the list, whichever view was on.
  useEffect(() => { if (props.sizing) setTab("list") }, [props.sizing])
  const showRow = (entry: AdminGoneModel) => {
    const at = models.findIndex((model) => aliasFor(model.provider, model.model) === entry.alias)
    open("list")
    if (at >= 0) {
      setFilter("")
      setSelected(at)
    }
  }
  const rows = models.map((model, index) => ({ model, index })).filter(({ model }) => !filter || model.provider.trim() === filter)

  const toggle = (index: number, enabled: boolean) => {
    const model = models[index]
    const { users } = usersOf(state, model)
    // A model a role still names cannot be turned off: its next call would fail. Say who to reassign, and change nothing.
    if (!enabled && users.length > 0) {
      notify({ tone: "bad", text: `${aliasFor(model.provider, model.model)} est utilisé par ${users.join(", ")} : réattribuez ces usages avant de le désactiver.` })
      return
    }
    replace(models.map((entry, at) => (at === index ? { ...entry, enabled } : entry)))
  }

  return (
    <div className="flex flex-col gap-4" data-screen-panel="models">
      <PageHead title="Modèles"
        sub="Les modèles que Bosco a le droit d’utiliser. Déclarez-les ici ou importez ceux qu’un fournisseur annonce, puis donnez-leur un rôle."
        action={<Button size="sm" data-action="add-model" disabled={busy || providers.length === 0} onClick={onAdd}><PlusIcon aria-hidden />Déclarer un modèle</Button>} />
      {alarming.length > 0 && (
        <Banner tone="bad" data-section="gone-alert"
          title={alarming.length === 1
            ? `Un modèle a disparu de ${providerName(providers, alarming[0].provider)} mais reste utilisé.`
            : `${alarming.length} modèles ont disparu de leur fournisseur mais restent utilisés.`}
          actions={<>
            {alarming.length === 1 && <Button size="sm" variant="outline" disabled={busy} onClick={() => props.onReplace(alarming[0].alias)}>Remplacer par…</Button>}
            <Button size="sm" variant="outline" onClick={() => showRow(alarming[0])}>Voir la ligne</Button>
          </>}>
          {alarming.map((entry) => `${entry.alias} (${entry.model}) — ${entry.used_by.map((used) => consumerOf(used).label).join(", ")}.`).join(" ")} Leurs appels échoueront.
        </Banner>
      )}
      {acknowledged.length > 0 && (
        <Banner tone="warn" role="group" data-section="gone-kept" title={`${acknowledged.map((entry) => entry.model).join(", ")} ${acknowledged.length === 1 ? "est gardé malgré sa disparition." : "sont gardés malgré leur disparition."}`}>
          Les appels de {[...new Set(acknowledged.flatMap((entry) => entry.used_by.map((used) => consumerOf(used).label)))].join(", ")} échoueront tant que {[...new Set(acknowledged.map((entry) => providerName(providers, entry.provider)))].join(", ")} ne le propose plus.
        </Banner>
      )}
      <div role="tablist" aria-label="Vues" className="flex gap-1 overflow-x-auto border-b">
        {([["list", "Utilisables par Bosco", models.length], ["discover", "Découvrir", null]] as const).map(([id, label, count]) => (
          <button key={id} type="button" role="tab" aria-selected={tab === id} data-action={`models-tab-${id}`} onClick={() => open(id)}
            className={cn("-mb-px inline-flex min-h-9 shrink-0 cursor-pointer items-center gap-1.5 border-0 border-b-2 border-transparent bg-transparent px-3 text-muted-foreground pointer-coarse:min-h-11", tab === id && "border-primary font-medium text-foreground")}>
            {count === null ? label : `${label} · ${count}`}
          </button>
        ))}
      </div>
      {discoverSeen && (
        <div hidden={tab !== "discover"} role="tabpanel" aria-label="Découvrir">
          <Discover models={models} providers={providers} state={state} busy={busy} initialProvider={filter} replace={replace} notify={notify}
            onSignedOut={props.onSignedOut} goRoles={props.goRoles} goProviders={props.goProviders}
            seeSelection={(providerId) => { setFilter(providerId); open("list") }} />
        </div>
      )}
      {tab !== "list" ? null : models.length === 0 ? (
        <EmptyState icon={<CubeIcon aria-hidden />} title="Aucun modèle" data-section="models-empty"
          actions={providers.length === 0
            ? <Button size="sm" onClick={props.goProviders}>Ajouter un fournisseur</Button>
            : <Button size="sm" disabled={busy} onClick={onAdd}><PlusIcon aria-hidden />Déclarer un modèle</Button>}>
          {providers.length === 0
            ? "Ajoutez d’abord un fournisseur : ses modèles pourront être déclarés ici."
            : "Déclarez un modèle ou choisissez-en parmi ceux qu’un fournisseur annonce (onglet Découvrir)."}
        </EmptyState>
      ) : (
        <>
          {providers.length > 1 && (
            <Field className="max-w-64">
              <FieldLabel htmlFor="models-provider-filter">Fournisseur</FieldLabel>
              <select id="models-provider-filter" className={SELECT} value={filter} onChange={(event) => setFilter(event.target.value)}>
                <option value="">Tous les fournisseurs</option>
                {providers.map((provider, index) => <option key={index} value={provider.id.trim()}>{providerName(providers, provider.id)}</option>)}
              </select>
            </Field>
          )}
          <div className={cn("grid grid-cols-[minmax(0,1fr)] items-start gap-3.5", current && "@3xl:grid-cols-[minmax(0,1fr)_21rem]")}>
            <section aria-label="Modèles déclarés" className="overflow-hidden rounded-xl border bg-card">
              <div className="hidden grid-cols-[minmax(0,1.4fr)_minmax(0,1fr)_4.5rem] gap-3 border-b bg-muted/50 px-3.5 py-2 text-meta font-medium tracking-wide text-muted-foreground uppercase @2xl:grid">
                <span>Modèle</span><span>Utilisé par</span><span className="text-center">Activé</span>
              </div>
              {rows.length === 0 && <p className="m-0 px-4 py-6 text-muted-foreground">Aucun modèle de ce fournisseur.</p>}
              <ul className="m-0 flex list-none flex-col divide-y p-0">
                {rows.map(({ model, index }) => {
                  const alias = aliasFor(model.provider, model.model)
                  const { users } = usersOf(state, model)
                  const isCurrent = selected === index
                  const problem = problems[index]
                  const gone = goneByAlias.get(alias)
                  const goneUsed = gone !== undefined && gone.used_by.length > 0
                  const goneTone = !gone ? undefined : goneUsed && !kept.has(alias) ? "bad" : "warn"
                  return (
                    <li key={index} data-model={alias} data-current={isCurrent ? "true" : undefined} data-tone={goneTone}
                      className={cn("flex flex-col", isCurrent && "bg-tint", (problem || goneTone === "bad") && !isCurrent && "bg-destructive/6 shadow-[inset_3px_0_0_var(--destructive)]",
                        goneTone === "warn" && !isCurrent && "shadow-[inset_3px_0_0_var(--warn)]")}>
                      <div className="flex items-center gap-3 pr-3.5">
                        <button type="button" aria-current={isCurrent ? "true" : undefined} data-action="select-model" onClick={() => setSelected(isCurrent ? null : index)}
                          className={cn("grid min-w-0 flex-1 cursor-pointer grid-cols-[minmax(0,1fr)] gap-x-3 gap-y-0.5 bg-transparent px-3.5 py-2.5 text-left text-foreground hover:bg-foreground/4 @2xl:grid-cols-[minmax(0,1.4fr)_minmax(0,1fr)] pointer-coarse:min-h-11", !model.enabled && "opacity-60")}>
                          <span className="flex min-w-0 flex-col">
                            <span className="truncate font-mono font-semibold" title={model.model}>{model.model.trim() || "(sans identifiant)"}</span>
                            <span className="truncate text-meta text-muted-foreground">
                              {providerName(providers, model.provider)} · {API_LABEL[model.api]}{model.default_variant ? ` · ${model.default_variant}` : ""}
                            </span>
                          </span>
                          <span className="truncate text-meta text-muted-foreground @2xl:self-center" title={users.join(", ")}>
                            {gone && <Pill tone={goneTone} className="mr-1.5">Disparu</Pill>}{unsized(model) && <Pill tone="warn" className="mr-1.5">Taille du contexte inconnue</Pill>}{users.length ? users.join(" · ") : "Inutilisé"}
                          </span>
                        </button>
                        <Switch checked={model.enabled} onCheckedChange={(on) => toggle(index, on === true)} aria-label={`Modèle ${alias} activé`} data-action="toggle-model" />
                      </div>
                      {problem && !isCurrent && <div className="px-3.5 pb-2.5"><FieldError id={`model-row-problem-${index}`}>{problem}</FieldError></div>}
                      {gone && (
                        <div className={cn("flex flex-wrap items-center gap-x-3 gap-y-1.5 px-3.5 pb-2.5 text-meta", goneTone === "bad" ? "text-destructive" : "text-warn")}>
                          <span className="min-w-0 flex-[1_1_14rem]">
                            {!goneUsed
                              ? `Disparu de ${providerName(providers, gone.provider)}, plus utilisé.`
                              : goneTone === "bad"
                                ? <>Disparu — encore utilisé par : <ConsumerLinks entries={gone.used_by} goRoles={props.goRoles} />.</>
                                : <>Disparu — gardé à votre demande. Utilisé par <ConsumerLinks entries={gone.used_by} goRoles={props.goRoles} /> ; les appels échouent.</>}
                          </span>
                          {goneUsed && <Button size="sm" variant="outline" disabled={busy} onClick={() => props.onReplace(alias)}>Remplacer par…</Button>}
                          {goneTone === "bad" && <Button size="sm" variant="outline" onClick={() => setKept(new Set([...kept, alias]))}>Garder quand même</Button>}
                        </div>
                      )}
                    </li>
                  )
                })}
              </ul>
            </section>
            {current && selected !== null && (
              <ModelDetail key={selected} index={selected} model={current} unsized={unsized(current)} {...props} />
            )}
          </div>
        </>
      )}
      <Hint>
        L’identifiant d’un modèle est opaque : <code className="font-mono">combo/claude-opus-5-5</code> derrière un proxy est
        un identifiant ordinaire. Un modèle retiré ne doit être nommé par aucun rôle.
      </Hint>
    </div>
  )
}

function ModelDetail({ index, model, providers, state, busy, replace, models, setSelected, problems, notify, onSignedOut, goRoles, acceptCapabilities, onReplace, sizing, unsized }: ModelsProps & { index: number; model: ModelDraft; unsized: boolean }) {
  const [usage, setUsage] = useState<AdminModelUsage | null>(null)
  const [reading, setReading] = useState(false)
  useEffect(() => {
    if (sizing?.index === index) document.getElementById(`model-context-${index}`)?.focus()
  }, [sizing, index])
  const alias = aliasFor(model.provider, model.model)
  const { saved, users } = usersOf(state, model)
  const inUse = users.length > 0
  const problem = problems[index]
  const variants = Object.keys(model.variants ?? {})
  // With none declared, such a catalogue generates one variant per effort tier at run time.
  const generated = variants.length === 0 && providers.find((provider) => provider.id.trim() === model.provider.trim())?.catalog_format === "omniroute"
  // Only the saved roles and layers are known here: the engine refuses a catalogue save that removes a
  // variant one of them names, and a later Roles save that names a removed one.
  const variantUsers = (name: string) => [
    ...(model.default_variant === name ? ["la variante par défaut du modèle"] : []),
    ...([["agents", state.agents], ["layers", state.layers]] as const).flatMap(([kind, list]) =>
      list.filter((entry) => entry.model === alias && entry.variant === name).map((entry) => roleLabel(`${kind}.${entry.role}`))),
  ]
  const update = (patch: Partial<ModelDraft>) => replace(models.map((entry, at) => (at === index ? { ...entry, ...patch } : entry)))
  const setCapability = <K extends CapabilityKey>(key: K, value: ModelDraft[K]) => replace(models.map((entry, at) => (at === index ? withCapability(entry, key, value) : entry)))

  // A value with no source is one nobody gave: the page says so and never fills it in by guessing.
  const editable = ["context_window", "max_output_tokens", "supports_tools", "images"] as const
  const missing = [...editable, "thinking" as const].filter((key) => sourceOf(model, key) === "unknown")
  const owning = providers.find((provider) => provider.id.trim() === model.provider.trim())
  // A proxy hides what its ids stand for, so a models.dev lookup could only guess; the engine refuses it too (422 proxy_alias).
  const proxied = owning?.proxy === true || owning?.catalog_format === "omniroute"
  const [proposal, setProposal] = useState<AdminCapabilitySuggestion | null>(null)
  const [looking, setLooking] = useState(false)
  const [lookupNote, setLookupNote] = useState<string | null>(null)

  // The owner types into the first value nobody gave: the source of what they enter becomes theirs.
  const complete = () => {
    const first = missing.find((key) => key !== "thinking")
    const target = first === "context_window" ? `model-context-${index}` : first === "max_output_tokens" ? `model-output-${index}` : first ? `model-${first}-${index}` : null
    if (target) document.getElementById(target)?.focus()
  }

  const lookup = async () => {
    setLooking(true)
    setProposal(null)
    setLookupNote(null)
    try {
      const found = await suggestCapabilities(alias)
      // Only what is still unknown is proposed: a value the provider or the owner gave is never replaced by a lookup.
      const fresh: AdminCapabilitySuggestion = {}
      for (const key of missing) if (found[key] !== undefined) Object.assign(fresh, { [key]: found[key] })
      if (Object.keys(fresh).length === 0) setLookupNote("models.dev n’apporte rien de plus que ce qui est déjà renseigné.")
      else setProposal(fresh)
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) onSignedOut()
      else if (error instanceof EngineError && error.code === "proxy_alias") setLookupNote("Cet identifiant est un alias de proxy : models.dev ne peut pas savoir quel modèle il cache. Saisissez ses capacités vous-même.")
      else if (error instanceof EngineError && error.code === "no_match") setLookupNote("models.dev ne trouve aucun modèle sans ambiguïté pour cet identifiant : rien n’est proposé. Saisissez ses capacités vous-même.")
      else if (error instanceof EngineError && error.status === 404) setLookupNote("models.dev ne connaît pas cet identifiant : rien n’est proposé.")
      else if (error instanceof EngineError && (error.status === 503 || error.unknown)) setLookupNote("models.dev est injoignable pour le moment : réessayez plus tard.")
      else setLookupNote(explain(error).text)
    } finally {
      setLooking(false)
    }
  }

  // Accepting is the only moment a proposal becomes data, and it is saved on its own, apart from the draft.
  const accept = () => {
    if (!proposal) return
    const accepted = (entry: ModelDraft): ModelDraft => {
      const sources = { ...entry.capability_sources }
      const patch: Partial<ModelDraft> = {}
      for (const [key, value] of Object.entries(proposal) as [CapabilityKey, never][]) {
        if (value === undefined) continue
        Object.assign(patch, { [key]: value })
        sources[key] = "models_dev"
      }
      return { ...entry, ...patch, capability_sources: sources }
    }
    setProposal(null)
    acceptCapabilities(alias, accepted)
  }

  const readUsage = async () => {
    setReading(true)
    try {
      setUsage(await modelUsage(alias))
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) onSignedOut()
      else notify({ tone: "bad", text: explain(error).text })
    } finally {
      setReading(false)
    }
  }

  const setApi = (api: ModelDraft["api"]) => {
    if (inUse && api !== model.api) {
      notify({ tone: "bad", text: `Utilisé comme ${API_LABEL[model.api]} par ${users.join(", ")} : changez d’abord ces rôles.` })
      return
    }
    update({ api })
  }

  return (
    <aside aria-label={`Détail de ${model.model.trim() || "ce modèle"}`} data-section="model-detail" className="flex flex-col gap-3.5 rounded-xl border bg-card p-4 @3xl:sticky @3xl:top-0">
      <div className="flex items-center gap-2">
        <h3 className="m-0 min-w-0 flex-1 truncate font-mono text-lead font-semibold" title={model.model}>{model.model.trim() || "Nouveau modèle"}</h3>
        <Pill tone={model.enabled ? "ok" : "muted"}>{model.enabled ? "Active" : "Désactivé"}</Pill>
        <Button size="icon-sm" variant="ghost" aria-label="Fermer le détail" onClick={() => setSelected(null)}><XIcon aria-hidden /></Button>
      </div>
      <p className="m-0 font-mono text-meta text-muted-foreground [overflow-wrap:anywhere]" data-model-alias>{alias}</p>
      <Field>
        <FieldLabel htmlFor={`model-label-${index}`}>Nom affiché</FieldLabel>
        <Input id={`model-label-${index}`} value={model.label ?? ""}
          onChange={(event: { target: { value: string } }) => update({ label: event.target.value || undefined })} />
      </Field>
      <Field>
        <FieldLabel htmlFor={`model-provider-${index}`}>Connexion</FieldLabel>
        <select id={`model-provider-${index}`} className={SELECT} value={model.provider}
          onChange={(event) => update({ provider: event.target.value })}>
          {providers.map((provider, at) => <option key={at} value={provider.id}>{provider.label?.trim() || provider.id || "(sans nom)"}</option>)}
        </select>
      </Field>
      <Field>
        <FieldLabel htmlFor={`model-id-${index}`}>Identifiant distant</FieldLabel>
        <Input id={`model-id-${index}`} value={model.model} placeholder="combo/claude-opus-5-5" data-model-id className="font-mono"
          aria-invalid={problem ? true : undefined} aria-describedby={problem ? `model-problem-${index}` : undefined}
          onChange={(event: { target: { value: string } }) => update({ model: event.target.value })} />
        {problem && <FieldError id={`model-problem-${index}`}>{problem}</FieldError>}
        <p className="m-0 text-meta text-muted-foreground">
          {inUse ? "Un rôle nomme cet alias : le renommer sera refusé à l’enregistrement tant que ce rôle le nomme." : "L’alias est la connexion suivie de cet identifiant : les rôles le nomment tel quel."}
        </p>
      </Field>
      <div className="flex flex-col gap-1.5">
        <span className="font-medium">Type d’API</span>
        <Seg label="Type d’API" value={model.api} onChange={setApi} options={[
          { value: "chat", label: API_LABEL.chat }, { value: "fim", label: API_LABEL.fim }, { value: "systemone", label: API_LABEL.systemone },
        ]} />
      </div>
      <Field>
        <FieldLabel htmlFor={`model-variant-${index}`}>Variante par défaut</FieldLabel>
        <select id={`model-variant-${index}`} className={SELECT} value={model.default_variant ?? ""} disabled={variants.length === 0}
          onChange={(event) => update({ default_variant: event.target.value || undefined })}>
          <option value="">— aucune variante</option>
          {model.default_variant && !variants.includes(model.default_variant) && <option value={model.default_variant}>{model.default_variant}</option>}
          {variants.map((variant) => <option key={variant} value={variant}>{variant}</option>)}
        </select>
        {variants.length === 0 && !generated && <p className="m-0 text-meta text-muted-foreground">Aucune variante : ajoutez-en une ci-dessous.</p>}
      </Field>
      <VariantsEditor variants={model.variants} generated={generated} usersOf={variantUsers} onChange={(next) => update({ variants: next })} />
      <div className="flex flex-col gap-2" data-section="model-capabilities">
        <span className="font-medium">Capacités</span>
        <div className="grid grid-cols-[repeat(2,minmax(0,1fr))] gap-2.5">
          <Field data-capability="context_window">
            <div className="flex flex-wrap items-center justify-between gap-1"><FieldLabel htmlFor={`model-context-${index}`}>Contexte</FieldLabel><Source source={sourceOf(model, "context_window")} /></div>
            <Input id={`model-context-${index}`} type="number" aria-invalid={unsized ? true : undefined} aria-describedby={unsized ? `model-context-missing-${index}` : undefined} value={model.context_window === undefined ? "" : String(model.context_window)}
              onChange={(event: { target: { value: string } }) => setCapability("context_window", event.target.value ? Number(event.target.value) : undefined)} />
          </Field>
          <Field data-capability="max_output_tokens">
            <div className="flex flex-wrap items-center justify-between gap-1"><FieldLabel htmlFor={`model-output-${index}`}>Sortie max</FieldLabel><Source source={sourceOf(model, "max_output_tokens")} /></div>
            <Input id={`model-output-${index}`} type="number" value={model.max_output_tokens === undefined ? "" : String(model.max_output_tokens)}
              onChange={(event: { target: { value: string } }) => setCapability("max_output_tokens", event.target.value ? Number(event.target.value) : undefined)} />
          </Field>
        </div>
        {unsized && (
          <div id={`model-context-missing-${index}`} data-section="context-missing" className="flex flex-col gap-1 rounded-lg border border-warn/45 bg-warn/8 p-2.5 text-meta">
            <p className="m-0 font-medium">Taille du contexte inconnue : aucune conversation ne peut utiliser ce modèle.</p>
            <p className="m-0">{CONTEXT_HELP.what} {CONTEXT_HELP.where}</p>
            <p className="m-0">{CONTEXT_HELP.doubt}</p>
          </div>
        )}
        {([["supports_tools", "Outils"], ["images", "Images"]] as const).map(([key, label]) => (
          <div key={key} data-capability={key} className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
            <label className="flex items-center gap-2 py-1 pointer-coarse:min-h-11">
              <input id={`model-${key}-${index}`} type="checkbox" checked={model[key] === true} onChange={(event) => setCapability(key, event.target.checked)} />{label}
            </label>
            <Source source={sourceOf(model, key)} />
          </div>
        ))}
        <div data-capability="thinking" className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
          <span>Raisonnement <span className="text-muted-foreground">{model.thinking ?? "non précisé"}</span></span>
          <Source source={sourceOf(model, "thinking")} />
        </div>
        {missing.length > 0 && (
          <div className="flex flex-col gap-2 rounded-lg bg-muted/50 p-2.5" data-section="capability-unknown">
            {proxied && (
              <p className="m-0 text-meta text-muted-foreground">
                Derrière un proxy, l’identifiant est un alias : il est impossible de savoir quel modèle il cache, donc rien n’est deviné. Ses capacités sont saisies par vous.
              </p>
            )}
            <div className="flex flex-wrap gap-2">
              <Button size="sm" variant="outline" onClick={complete}>Compléter</Button>
              {!proxied && (
                <Button size="sm" variant="outline" disabled={busy || looking || !saved} data-action="lookup-models-dev" onClick={() => void lookup()}>
                  {looking ? "Recherche…" : "Chercher sur models.dev"}
                </Button>
              )}
            </div>
            {!saved && <p className="m-0 text-meta text-muted-foreground">Enregistrez d’abord ce modèle : models.dev est interrogé sur un modèle existant.</p>}
            {lookupNote && <p className="m-0 text-meta text-muted-foreground" role="status">{lookupNote}</p>}
          </div>
        )}
        {proposal && (
          <section aria-label="Proposition de models.dev" data-section="capability-proposal" className="flex flex-col gap-2 rounded-lg border border-info/40 bg-info/6 p-2.5">
            <p className="m-0 text-meta text-muted-foreground">models.dev propose ces valeurs. Rien n’est enregistré tant que vous n’avez pas accepté.</p>
            <ul className="m-0 flex list-none flex-col gap-0.5 p-0">
              {PROPOSAL_LABEL.filter(([key]) => proposal[key] !== undefined).map(([key, label]) => (
                <li key={key} className="flex flex-wrap gap-x-2"><span className="text-muted-foreground">{label}</span><b className="font-medium">{proposed(proposal[key])}</b></li>
              ))}
            </ul>
            <div className="flex flex-wrap gap-2">
              <Button size="sm" disabled={busy} onClick={accept}>Accepter</Button>
              <Button size="sm" variant="ghost" onClick={() => setProposal(null)}>Ignorer</Button>
            </div>
          </section>
        )}
      </div>
      <details className="border-t pt-3" data-section="model-advanced">
        <FoldSummary>Avancé</FoldSummary>
        <div className="grid grid-cols-[minmax(0,1fr)] gap-2.5 pt-3">
          <Field>
            <FieldLabel htmlFor={`model-thinking-${index}`}>Raisonnement (ancien réglage)</FieldLabel>
            <Input id={`model-thinking-${index}`} value={model.thinking ?? ""} aria-describedby={`model-thinking-help-${index}`}
              onChange={(event: { target: { value: string } }) => setCapability("thinking", event.target.value || undefined)} />
            <p id={`model-thinking-help-${index}`} className="m-0 text-meta text-muted-foreground">
              Bosco ignore ce réglage. Pour l’effort, utilisez une variante par défaut.
            </p>
          </Field>
          <Field>
            <FieldLabel htmlFor={`model-history-${index}`}>Historique du raisonnement</FieldLabel>
            <select id={`model-history-${index}`} className={SELECT} value={model.reasoning_history ?? "preserve"}
              onChange={(event) => update({ reasoning_history: event.target.value === "omit" ? "omit" : undefined })}>
              <option value="preserve">Renvoyé au modèle</option>
              <option value="omit">Retiré</option>
            </select>
          </Field>
          <Field>
            <FieldLabel htmlFor={`model-parallel-${index}`}>Appels d’outils en parallèle</FieldLabel>
            <select id={`model-parallel-${index}`} className={SELECT} value={String(model.supports_parallel_tool_calls ?? "")}
              onChange={(event) => update({ supports_parallel_tool_calls: event.target.value ? event.target.value === "true" : undefined })}>
              <option value="">Non précisé</option>
              <option value="true">Acceptés</option>
              <option value="false">Refusés</option>
            </select>
          </Field>
          {([["max_input_tokens", "Entrée max (jetons)"], ["max_message_tokens", "Message max (jetons)"]] as const).map(([key, label]) => (
            <Field key={key}>
              <FieldLabel htmlFor={`model-${key}-${index}`}>{label}</FieldLabel>
              <Input id={`model-${key}-${index}`} type="number" min={1} value={String(model[key] ?? "")}
                onChange={(event: { target: { value: string } }) => update({ [key]: event.target.value ? Number(event.target.value) : undefined })} />
            </Field>
          ))}
        </div>
      </details>
      <div className="flex flex-col gap-1.5" data-section="model-used-by">
        <span className="font-medium">Utilisé par</span>
        {users.length === 0 ? <p className="m-0 text-muted-foreground">Aucun rôle, persona ni workflow ne le nomme.</p> : (
          <ul className="m-0 flex list-none flex-col gap-1 p-0">
            {(saved?.used_by ?? []).map((entry) => {
              const consumer = consumerOf(entry)
              return (
                <li key={entry} className="flex items-center gap-2">
                  <Pill>{consumer.kind === "persona" ? "Persona" : consumer.kind === "workflow" ? "Workflow" : "Rôle"}</Pill>
                  {consumer.kind === "role"
                    ? <button type="button" className="cursor-pointer border-0 bg-transparent p-0 text-info hover:underline" onClick={goRoles}>{consumer.label}</button>
                    : <a className="text-info no-underline hover:underline" href={`#${consumer.kind === "persona" ? "personas" : "workflows"}/${encodeURIComponent(consumer.name)}`}>{consumer.label}</a>}
                </li>
              )
            })}
          </ul>
        )}
        {saved && (
          <div className="flex flex-wrap gap-2">
            <Button size="sm" variant="outline" disabled={busy || reading} data-action="check-usage" onClick={() => void readUsage()}>
              <WarningCircleIcon aria-hidden />Lire les dépendances
            </Button>
            {inUse && <Button size="sm" variant="outline" disabled={busy} data-action="replace-model" onClick={() => onReplace(alias)}>Remplacer par…</Button>}
          </div>
        )}
        {usage && (
          <Facts rows={[
            ["Rôles", usage.roles.length ? usage.roles.map(roleLabel).join(", ") : "aucun"],
            ["Personas", usage.personas.length ? usage.personas.join(", ") : "aucun"],
            ["Workflows", usage.workflows.length ? usage.workflows.join(", ") : "aucun"],
            ["Conversations", String(usage.conversations)],
          ]} />
        )}
      </div>
      <div className="flex flex-col gap-1.5 border-t pt-3">
        <Button size="sm" variant="outline" disabled={inUse} aria-label={`Retirer ${alias}`} data-action="remove-model"
          onClick={() => { replace(models.filter((_, at) => at !== index)); setSelected(null) }}>
          <TrashIcon aria-hidden />Retirer de la sélection
        </Button>
        {inUse && <p className="m-0 text-meta text-muted-foreground">Utilisé par {users.join(", ")}. Réattribuez ces usages dans Rôles pour pouvoir le désactiver ou le retirer.</p>}
      </div>
    </aside>
  )
}
