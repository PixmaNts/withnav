import { ownerZone } from "../owner-zone"
import { useEffect, useMemo, useRef, useState } from "react"
import { ArrowClockwiseIcon, CaretDownIcon, CaretRightIcon, CubeIcon, KeyIcon, MagnifyingGlassIcon, SpinnerGapIcon, WarningCircleIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Seg } from "@/components/seg"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Loading, Pill, plural } from "../../ui"
import { EngineError } from "../api"
import { discoverModels, type AdminDiscoveredModel, type AdminDiscovery, type AdminGoneModel, type AdminState, type ModelDraft, type ProviderDraft } from "../admin-api"
import { Banner, ConsumerLinks, EmptyState, SELECT, type Notify } from "./parts"
import { lacksKey, API_LABEL, MAX_MODELS, aliasFor, consumerOf, declareDiscovered, explain, prefixOf, providerName, thousands } from "./shared"

/** A group shows this many ids, then the rest on request: a catalogue of hundreds stays readable. */
export const GROUP_LIMIT = 20

type Listing = { data?: AdminDiscovery; failure?: string; loading: boolean }

/** One line of the listing: an id the provider announces, or one it announced before and no longer does. */
type Row = { id: string; prefix: string; announced?: AdminDiscoveredModel; isNew: boolean; gone: boolean }
type Filter = "selected" | "new" | "gone" | "tools"

export type DiscoverProps = {
  models: ModelDraft[]
  providers: ProviderDraft[]
  state: AdminState
  busy: boolean
  initialProvider: string
  replace: (next: ModelDraft[]) => void
  notify: Notify
  onSignedOut: () => void
  goRoles: () => void
  goProviders: () => void
  /** Leaves this view for the list of the declared models of one connection. */
  seeSelection: (providerId: string) => void
}

const when = (raw: string | undefined) => {
  const date = raw ? new Date(raw) : null
  if (!date || Number.isNaN(date.getTime())) return null
  return `${date.toLocaleDateString("fr-FR", { timeZone: ownerZone(), dateStyle: "medium" })} à ${date.toLocaleTimeString("fr-FR", { timeZone: ownerZone(), timeStyle: "short" })}`
}

function rowsOf(data: AdminDiscovery): Row[] {
  // A first listing reports every id as new, which is no news: nothing is flagged until there is something to compare.
  const everythingNew = data.models.length > 1 && data.new.length === data.models.length
  const fresh = new Set(everythingNew ? [] : data.new)
  const announced = new Set(data.models.map((model) => model.id))
  return [
    ...data.models.map((model) => ({ id: model.id, prefix: model.prefix || prefixOf(model.id), announced: model, isNew: fresh.has(model.id), gone: false })),
    ...data.gone.filter((id) => !announced.has(id)).map((id) => ({ id, prefix: prefixOf(id), isNew: false, gone: true })),
  ]
}

/** What the provider announced for one id, as one muted line; nothing announced is said as such, never guessed. */
export function announcedLine(model: AdminDiscoveredModel | undefined) {
  if (!model) return null
  const known = [
    model.context_window !== undefined ? `contexte ${thousands(model.context_window)}` : "",
    model.proxy_context_window !== undefined ? `contexte ${thousands(model.proxy_context_window)} selon le proxy` : "",
    model.max_output_tokens !== undefined ? `sortie ${thousands(model.max_output_tokens)}` : "",
    model.supports_tools ? "outils" : "",
  ].filter(Boolean)
  return known.length ? known.join(" · ") : "capacités non annoncées"
}

export function Discover(props: DiscoverProps) {
  const { models, providers, state, busy, replace, notify, onSignedOut, goRoles, goProviders, seeSelection } = props
  const choices = providers.filter((provider) => provider.id.trim())
  const [pid, setPid] = useState(() => (choices.some((provider) => provider.id.trim() === props.initialProvider) ? props.initialProvider : choices[0]?.id.trim() ?? ""))
  const [listings, setListings] = useState<Record<string, Listing>>({})
  const [diff, setDiff] = useState<{ provider: string; added: number; gone: number } | null>(null)
  const [search, setSearch] = useState("")
  const [filter, setFilter] = useState<Filter | null>(null)
  const [closed, setClosed] = useState<Record<string, boolean>>({})
  const [expanded, setExpanded] = useState<Record<string, boolean>>({})
  const asked = useRef(new Set<string>())

  const saved = state.providers.find((provider) => provider.id === pid)
  const name = providerName(providers, pid)
  const noKey = saved !== undefined && lacksKey(saved)
  const listable = saved !== undefined && !noKey
  const listing = listings[pid]

  const load = async (id: string, refreshed: boolean) => {
    setListings((current) => ({ ...current, [id]: { ...current[id], failure: undefined, loading: true } }))
    try {
      const data = await discoverModels(id)
      setListings((current) => ({ ...current, [id]: { data: data.ok ? data : undefined, failure: data.ok ? undefined : `Découverte impossible : ${[data.status, data.error].filter((part) => part !== undefined && part !== "").join(" ") || "sans réponse"}`, loading: false } }))
      if (refreshed && data.ok) setDiff({ provider: id, added: data.models.length > 1 && data.new.length === data.models.length ? 0 : data.new.length, gone: data.gone.length })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      setListings((current) => ({ ...current, [id]: { data: current[id]?.data, failure: `Découverte impossible : ${explain(error).text}`, loading: false } }))
    }
  }

  // The first look at a connection asks for its list once; the owner asks again with « Rafraîchir ».
  useEffect(() => {
    if (!pid || !listable || asked.current.has(pid)) return
    asked.current.add(pid)
    void load(pid, false)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pid, listable])

  const data = listing?.data
  const rows = useMemo(() => (data ? rowsOf(data) : []), [data])
  const declared = (id: string) => models.findIndex((model) => model.provider.trim() === pid && model.model.trim() === id)
  const goneOf = (id: string): AdminGoneModel | undefined => state.gone_models.find((entry) => entry.alias === aliasFor(pid, id))

  const counts = {
    selected: rows.filter((row) => declared(row.id) >= 0).length,
    new: rows.filter((row) => row.isNew).length,
    gone: rows.filter((row) => row.gone).length,
    tools: rows.filter((row) => row.announced?.supports_tools).length,
  }
  const needle = search.trim().toLowerCase()
  const shown = rows.filter((row) => {
    if (needle && !row.id.toLowerCase().includes(needle)) return false
    if (filter === "selected") return declared(row.id) >= 0
    if (filter === "new") return row.isNew
    if (filter === "gone") return row.gone
    if (filter === "tools") return row.announced?.supports_tools === true
    return true
  })
  const groups = useMemo(() => {
    const byPrefix = new Map<string, Row[]>()
    for (const row of shown) byPrefix.set(row.prefix, [...(byPrefix.get(row.prefix) ?? []), row])
    return [...byPrefix.entries()].sort(([a], [b]) => a.localeCompare(b))
  }, [shown])
  const filtering = needle !== "" || filter !== null

  /** Removing a model a role still names would break its next call: refuse, name who, change nothing. */
  const usersOf = (id: string) => state.models.find((model) => model.alias === aliasFor(pid, id))?.used_by.map((entry) => consumerOf(entry).label) ?? []

  const select = (row: Row, on: boolean, next: ModelDraft[]): ModelDraft[] | null => {
    const at = next.findIndex((model) => model.provider.trim() === pid && model.model.trim() === row.id)
    if (on) {
      if (at >= 0 || !row.announced) return next
      return [...next, declareDiscovered(pid, row.announced)]
    }
    if (at < 0) return next
    const users = usersOf(row.id)
    if (users.length > 0) {
      notify({ tone: "bad", text: `${aliasFor(pid, row.id)} est utilisé par ${users.join(", ")} : réattribuez ces usages avant de le retirer.` })
      return null
    }
    return next.filter((_, index) => index !== at)
  }

  const change = (targets: Row[], on: boolean) => {
    let next = models
    // A refused row (still used) keeps its tick and has told the owner why; the other rows of a bulk change still apply.
    for (const row of targets) next = select(row, on, next) ?? next
    if (next.length > MAX_MODELS && next.length > models.length) {
      notify({ tone: "bad", text: `Cet ajout dépasserait la limite de ${MAX_MODELS} modèles (${models.length} déclarés, ${next.length - models.length} sélectionnés) : désélectionnez-en ou retirez des modèles. Rien n’a été ajouté.` })
      return
    }
    if (next !== models) replace(next)
  }

  /** The listing carries no API type, so the owner states it here: a layer only offers the models declared with its own. */
  const setApi = (at: number, api: ModelDraft["api"]) => {
    const users = usersOf(models[at].model.trim())
    if (users.length > 0) {
      notify({ tone: "bad", text: `Utilisé comme ${API_LABEL[models[at].api]} par ${users.join(", ")} : changez d’abord ces rôles.` })
      return
    }
    replace(models.map((model, index) => (index === at ? { ...model, api } : model)))
  }

  const selectable = (row: Row) => !row.gone && row.announced !== undefined

  if (choices.length === 0) {
    return (
      <EmptyState icon={<CubeIcon aria-hidden />} title="Aucun fournisseur" actions={<Button size="sm" onClick={goProviders}>Ajouter un fournisseur</Button>}>
        Ajoutez d’abord un fournisseur : la liste de ses modèles pourra être lue ici.
      </EmptyState>
    )
  }

  const reload = async () => {
    asked.current.add(pid)
    await load(pid, true)
  }
  const refreshing = listing?.loading === true
  const total = models.length
  const mine = models.filter((model) => model.provider.trim() === pid).length

  return (
    <div className="flex flex-col gap-3" data-section="discover">
      <div className="flex flex-wrap items-end gap-3">
        <Seg label="Fournisseur" value={pid} onChange={(value) => { setPid(value); setDiff(null); setFilter(null); setSearch("") }}
          options={choices.map((provider) => ({ value: provider.id.trim(), label: providerName(providers, provider.id) }))} />
        <Button size="sm" variant="outline" className="ml-auto" disabled={!listable || refreshing || busy} data-action="refresh-discovery" onClick={() => void reload()}>
          {refreshing ? <SpinnerGapIcon aria-hidden className="animate-spin" /> : <ArrowClockwiseIcon aria-hidden />}Rafraîchir
        </Button>
      </div>

      {diff && diff.provider === pid && (
        <Banner tone="ok" role="group" data-section="discover-diff" title={diff.added + diff.gone === 0 ? "Rien n’a changé." : `${plural(diff.added, "nouveau", "nouveaux")}, ${plural(diff.gone, "disparu", "disparus")}.`}
          actions={diff.added + diff.gone === 0 ? undefined : (
            <>
              {diff.added > 0 && <Button size="sm" variant="outline" onClick={() => setFilter("new")}>Voir les nouveaux</Button>}
              {diff.gone > 0 && <Button size="sm" variant="outline" onClick={() => setFilter("gone")}>Voir les disparus</Button>}
            </>
          )}>
          Votre sélection a été conservée.
        </Banner>
      )}

      {!saved ? (
        <EmptyState icon={<CubeIcon aria-hidden />} title="Connexion non enregistrée" actions={<Button size="sm" onClick={goProviders}>Voir le fournisseur</Button>}>
          {name} n’existe pas encore dans le service : enregistrez-la, puis sa liste de modèles pourra être demandée.
        </EmptyState>
      ) : noKey ? (
        <EmptyState icon={<KeyIcon aria-hidden />} title="Clé manquante" actions={<Button size="sm" onClick={goProviders}>Ajouter la clé</Button>}>
          {name} n’a pas de clé : impossible de demander sa liste de modèles. Les modèles déjà sélectionnés restent.
        </EmptyState>
      ) : listing?.failure && !data ? (
        <EmptyState icon={<WarningCircleIcon aria-hidden />} title={listing.failure} actions={<Button size="sm" onClick={goProviders}>Voir le fournisseur</Button>}>
          {name} n’a pas pu lister ses modèles. Les modèles déjà sélectionnés restent, avec leurs capacités. Rien n’a été modifié.
        </EmptyState>
      ) : !data ? (
        <Loading rows={4} label="Lecture de la liste du fournisseur" />
      ) : (
        <>
          {listing?.failure && <Banner tone="warn" title={listing.failure}>La liste affichée date de la dernière lecture réussie.</Banner>}
          <div className="flex flex-col gap-2.5">
            <p className="m-0 text-meta text-muted-foreground">
              {plural(data.models.length, "modèle")} · {plural(groups.length, "groupe")}{when(data.fetched_at) ? ` · rafraîchi le ${when(data.fetched_at)}` : ""}
            </p>
            <div className="relative">
              <MagnifyingGlassIcon aria-hidden className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" />
              <Input aria-label="Chercher un modèle" placeholder="Chercher un modèle" value={search} className="pl-8"
                onChange={(event: { target: { value: string } }) => setSearch(event.target.value)} />
            </div>
            <div role="group" aria-label="Filtres" className="flex flex-wrap gap-1.5">
              {([["selected", "Déjà sélectionnés"], ["new", "Nouveaux"], ["gone", "Disparus"], ["tools", "Outils"]] as const).map(([key, label]) => (
                <button key={key} type="button" aria-pressed={filter === key} onClick={() => setFilter(filter === key ? null : key)}
                  className={cn("inline-flex min-h-7 cursor-pointer items-center gap-1.5 rounded-full border bg-background px-2.5 text-xs pointer-coarse:min-h-11", filter === key && "border-primary bg-tint font-medium")}>
                  {label}<span className="text-muted-foreground">{counts[key]}</span>
                </button>
              ))}
            </div>
          </div>

          {groups.length === 0 ? (
            <p className="m-0 rounded-xl border bg-card px-4 py-6 text-muted-foreground">
              {rows.length === 0 ? `${name} n’annonce aucun modèle.` : <>Aucun modèle ne correspond. <button type="button" className="cursor-pointer border-0 bg-transparent p-0 text-info hover:underline" onClick={() => { setSearch(""); setFilter(null) }}>Effacer la recherche et les filtres</button></>}
            </p>
          ) : (
            <div className="flex flex-col gap-2.5">
              {groups.map(([prefix, items]) => {
                const open = filtering || !closed[prefix]
                const picked = items.filter((row) => declared(row.id) >= 0)
                const choosable = items.filter(selectable)
                const all = choosable.length > 0 && choosable.every((row) => declared(row.id) >= 0)
                const visible = expanded[prefix] ? items : items.slice(0, GROUP_LIMIT)
                const meta = [
                  picked.length ? `${plural(picked.length, "sélectionné")}` : "",
                  items.filter((row) => row.isNew).length ? plural(items.filter((row) => row.isNew).length, "nouveau", "nouveaux") : "",
                  items.filter((row) => row.gone).length ? plural(items.filter((row) => row.gone).length, "disparu") : "",
                ].filter(Boolean).join(" · ")
                return (
                  <section key={prefix} data-group={prefix} className="overflow-hidden rounded-xl border bg-card">
                    <div className="flex items-center gap-2 bg-muted/40 pr-3.5">
                      <button type="button" aria-expanded={open} className="flex min-h-10 min-w-0 flex-1 cursor-pointer items-center gap-2 border-0 bg-transparent px-3.5 text-left pointer-coarse:min-h-11"
                        onClick={() => setClosed({ ...closed, [prefix]: open })}>
                        {open ? <CaretDownIcon aria-hidden className="size-4 shrink-0" /> : <CaretRightIcon aria-hidden className="size-4 shrink-0" />}
                        <span className="truncate font-mono font-semibold">{prefix}</span>
                        <Pill>{items.length}</Pill>
                        {meta && <span className="truncate text-meta text-muted-foreground">{meta}</span>}
                      </button>
                      {choosable.length > 0 && (
                        <label className="flex shrink-0 items-center gap-1.5 text-meta text-muted-foreground">
                          <input type="checkbox" aria-label={`Sélectionner tout le groupe ${prefix}`} checked={all} disabled={busy}
                            onChange={() => change(choosable, !all)} />
                          {picked.length ? `${picked.length}/${items.length}` : "tout"}
                        </label>
                      )}
                    </div>
                    {open && (
                      <ul className="m-0 flex list-none flex-col divide-y p-0">
                        {visible.map((row) => {
                          const at = declared(row.id)
                          const gone = row.gone ? goneOf(row.id) : undefined
                          const goneUsed = gone !== undefined && gone.used_by.length > 0
                          return (
                            <li key={row.id} data-discovered={row.id} data-tone={goneUsed ? "bad" : row.gone ? "warn" : undefined}
                              className={cn("flex flex-col gap-1 px-3.5 py-2", goneUsed && "bg-destructive/6 shadow-[inset_3px_0_0_var(--destructive)]")}>
                              <label className="flex min-h-8 items-center gap-2.5 pointer-coarse:min-h-11">
                                <input type="checkbox" checked={at >= 0} disabled={busy || (row.gone && at < 0)} onChange={(event) => change([row], event.target.checked)} />
                                <span className="min-w-0 flex-1 font-mono [overflow-wrap:anywhere]">{row.id}</span>
                                {row.isNew && <Pill tone="info">Nouveau</Pill>}
                                {row.gone && <Pill tone={goneUsed ? "bad" : "warn"}>Disparu</Pill>}
                              </label>
                              {row.announced && <span className="pl-6.5 text-meta text-muted-foreground">{announcedLine(row.announced)}</span>}
                              {at >= 0 && !row.gone && (
                                <label className="flex flex-wrap items-center gap-2 pl-6.5 text-meta text-muted-foreground">
                                  Type d’API
                                  <select aria-label={`Type d’API de ${row.id}`} className={cn(SELECT, "w-auto")} value={models[at].api} disabled={busy}
                                    onChange={(event) => setApi(at, event.target.value as ModelDraft["api"])}>
                                    {(Object.keys(API_LABEL) as ModelDraft["api"][]).map((api) => <option key={api} value={api}>{API_LABEL[api]}</option>)}
                                  </select>
                                </label>
                              )}
                              {goneUsed && (
                                <span className="pl-6.5 text-meta text-destructive">
                                  Disparu — encore utilisé par : <ConsumerLinks entries={gone.used_by} goRoles={goRoles} />.
                                </span>
                              )}
                            </li>
                          )
                        })}
                      </ul>
                    )}
                    {open && !expanded[prefix] && items.length > GROUP_LIMIT && (
                      <div className="border-t px-3.5 py-1.5">
                        <Button size="sm" variant="link" onClick={() => setExpanded({ ...expanded, [prefix]: true })}>Afficher les {items.length - GROUP_LIMIT} autres</Button>
                      </div>
                    )}
                  </section>
                )
              })}
            </div>
          )}

          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 rounded-xl border bg-card px-3.5 py-2.5" data-section="discover-foot">
            <span className="min-w-0 flex-1 text-muted-foreground">{plural(mine, "modèle")} de {name} dans la sélection · {total} au total</span>
            <Button size="sm" variant="outline" onClick={() => seeSelection(pid)}>Voir la sélection</Button>
          </div>
        </>
      )}
    </div>
  )
}
