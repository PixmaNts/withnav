import { useState } from "react"
import { CubeIcon, PlusIcon, TrashIcon, WarningCircleIcon, XIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Seg } from "@/components/seg"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import { Facts, Pill } from "../../ui"
import { EngineError } from "../api"
import { modelUsage, type AdminModel, type AdminModelUsage, type AdminState, type ModelDraft, type ProviderDraft } from "../admin-api"
import { EmptyState, FieldError, Hint, PageHead, SELECT, type Notify } from "./parts"
import { API_LABEL, aliasFor, consumerOf, explain, roleLabel } from "./shared"

export type ModelsProps = {
  models: ModelDraft[]
  providers: ProviderDraft[]
  state: AdminState
  busy: boolean
  selected: number | null
  setSelected: (index: number | null) => void
  replace: (next: ModelDraft[]) => void
  problems: Record<number, string>
  filter: string
  setFilter: (providerId: string) => void
  notify: Notify
  onSignedOut: () => void
  goRoles: () => void
  goProviders: () => void
  onAdd: () => void
}

const providerName = (providers: ProviderDraft[], id: string) => {
  const provider = providers.find((entry) => entry.id.trim() === id.trim())
  return provider?.label?.trim() || id.trim() || "(sans connexion)"
}

/** Who names the model today, by the service's own account of the saved catalogue. */
const usersOf = (state: AdminState, draft: ModelDraft): { saved: AdminModel | undefined; users: string[] } => {
  const saved = state.models.find((model) => model.alias === aliasFor(draft.provider, draft.model))
  return { saved, users: saved?.used_by.map((entry) => consumerOf(entry).label) ?? [] }
}

export function ModelsScreen(props: ModelsProps) {
  const { models, providers, state, busy, selected, setSelected, replace, problems, filter, setFilter, notify, onAdd } = props
  const current = selected !== null ? models[selected] : undefined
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
        sub="Les modèles que l’assistant a le droit d’utiliser. Déclarez-les ici ou importez ceux qu’un fournisseur annonce, puis donnez-leur un rôle."
        action={<Button size="sm" data-action="add-model" disabled={busy || providers.length === 0} onClick={onAdd}><PlusIcon aria-hidden />Déclarer un modèle</Button>} />
      {models.length === 0 ? (
        <EmptyState icon={<CubeIcon aria-hidden />} title="Aucun modèle" data-section="models-empty"
          actions={providers.length === 0
            ? <Button size="sm" onClick={props.goProviders}>Ajouter un fournisseur</Button>
            : <Button size="sm" disabled={busy} onClick={onAdd}><PlusIcon aria-hidden />Déclarer un modèle</Button>}>
          {providers.length === 0
            ? "Ajoutez d’abord un fournisseur : ses modèles pourront être déclarés ici."
            : "Déclarez un modèle ou importez ceux qu’un fournisseur annonce (Fournisseurs › Modifier › Tester et lister les modèles)."}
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
                  return (
                    <li key={index} data-model={alias} data-current={isCurrent ? "true" : undefined}
                      className={cn("flex flex-col", isCurrent && "bg-tint", problem && !isCurrent && "bg-destructive/6 shadow-[inset_3px_0_0_var(--destructive)]")}>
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
                            {users.length ? users.join(" · ") : "Inutilisé"}
                          </span>
                        </button>
                        <Switch checked={model.enabled} onCheckedChange={(on) => toggle(index, on === true)} aria-label={`Modèle ${alias} activé`} data-action="toggle-model" />
                      </div>
                      {problem && !isCurrent && <div className="px-3.5 pb-2.5"><FieldError id={`model-row-problem-${index}`}>{problem}</FieldError></div>}
                    </li>
                  )
                })}
              </ul>
            </section>
            {current && selected !== null && (
              <ModelDetail key={selected} index={selected} model={current} {...props} />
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

function ModelDetail({ index, model, providers, state, busy, replace, models, setSelected, problems, notify, onSignedOut, goRoles }: ModelsProps & { index: number; model: ModelDraft }) {
  const [usage, setUsage] = useState<AdminModelUsage | null>(null)
  const [reading, setReading] = useState(false)
  const alias = aliasFor(model.provider, model.model)
  const { saved, users } = usersOf(state, model)
  const inUse = users.length > 0
  const problem = problems[index]
  const variants = Object.keys(model.variants ?? {})
  const update = (patch: Partial<ModelDraft>) => replace(models.map((entry, at) => (at === index ? { ...entry, ...patch } : entry)))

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
      </Field>
      <div className="flex flex-col gap-1.5">
        <span className="font-medium">Capacités</span>
        <div className="grid grid-cols-[repeat(2,minmax(0,1fr))] gap-2.5">
          <Field>
            <FieldLabel htmlFor={`model-context-${index}`}>Contexte</FieldLabel>
            <Input id={`model-context-${index}`} type="number" value={model.context_window === undefined ? "" : String(model.context_window)}
              onChange={(event: { target: { value: string } }) => update({ context_window: event.target.value ? Number(event.target.value) : undefined })} />
          </Field>
          <Field>
            <FieldLabel htmlFor={`model-output-${index}`}>Sortie max</FieldLabel>
            <Input id={`model-output-${index}`} type="number" value={model.max_output_tokens === undefined ? "" : String(model.max_output_tokens)}
              onChange={(event: { target: { value: string } }) => update({ max_output_tokens: event.target.value ? Number(event.target.value) : undefined })} />
          </Field>
        </div>
        <label className="flex items-center gap-2 py-1 pointer-coarse:min-h-11">
          <input type="checkbox" checked={model.supports_tools} onChange={(event) => update({ supports_tools: event.target.checked })} />Outils
        </label>
        <Facts rows={[
          ["Images", model.images === undefined ? "non précisé" : model.images ? "oui" : "non"],
          ["Raisonnement", model.thinking ?? "non précisé"],
        ]} />
      </div>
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
          <div><Button size="sm" variant="outline" disabled={busy || reading} data-action="check-usage" onClick={() => void readUsage()}>
            <WarningCircleIcon aria-hidden />Lire les dépendances
          </Button></div>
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
