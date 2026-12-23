import { ownerZone } from "./owner-zone"
import { useEffect, useId, useRef, useState, useSyncExternalStore, type FormEvent } from "react"
import { ArrowCounterClockwiseIcon, MagnifyingGlassIcon, PlusIcon, TrashIcon, WarningIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { HttpError } from "@withnav/chat"
import { Button } from "@/components/ui/button"
import { Field, FieldDescription, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import { Textarea } from "@/components/ui/textarea"
import { addFact, getMemory, removeFact, type MemoryFact } from "./conversation-client"
import { nameOf } from "./persona-names"

/**
 * A persona's memory in the editor: the facts the owner added here or asked it to note in a conversation (its
 * memory_remember), read with GET .../memory, and the owner's unsaved changes to them. Like the definition, they wait for Save: a fact typed here is added then, a fact marked for
 * removal is removed then and can be restored until then. Discard writes nothing. The staged changes outlive the
 * screen, per persona, so switching persona or screen keeps them; nothing is ever shown under another persona.
 */
export const MAX_FACT_CHARS = 1000

type Added = { key: string; text: string; error?: string }
export type MemoryEntry = {
  status: "loading" | "ready" | "error" | "unavailable"
  error?: string
  facts: MemoryFact[]
  adds: Added[]
  /** Facts marked for removal, by id, with the error of a removal Save could not make. */
  removes: Record<string, string | null>
  notice: string | null
}

const entries = new Map<string, MemoryEntry>()
const listeners = new Set<() => void>()
let version = 0
const set = (id: string, e: MemoryEntry) => { entries.set(id, e); version++; listeners.forEach((l) => l()) }
const update = (id: string, f: (e: MemoryEntry) => MemoryEntry) => { const e = entries.get(id); if (e) set(id, f(e)) }
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }
export const useMemoryVersion = () => useSyncExternalStore(subscribe, () => version, () => 0)
export const memoryOf = (id: string) => entries.get(id)

let keys = 0

/** Whether Save has something to do in `persona`'s memory. */
export function memoryDirty(id: string): boolean {
  const e = entries.get(id)
  return !!e && (e.adds.length > 0 || Object.keys(e.removes).length > 0)
}

function readError(e: unknown): Pick<MemoryEntry, "status" | "error"> {
  if (e instanceof HttpError && e.reason === "memory_unavailable") return { status: "unavailable" }
  if (e instanceof HttpError && e.status === 403) return { status: "error", error: "Réservé au navigateur appairé du propriétaire." }
  return { status: "error", error: e instanceof Error ? e.message : String(e) }
}

/** Reads `persona`'s facts; staged changes are kept. Reading never writes. */
export async function loadMemory(id: string, onUnauthorized: () => void) {
  const kept = entries.get(id)
  if (!kept) set(id, { status: "loading", facts: [], adds: [], removes: {}, notice: null })
  try {
    const read = await getMemory(id, onUnauthorized)
    update(id, (e) => ({ ...e, status: "ready", error: undefined, facts: read.facts }))
  } catch (err) {
    update(id, (e) => (e.status === "ready" ? { ...e, notice: `Mémoire non relue : ${readError(err).error ?? "indisponible"}.` } : { ...e, ...readError(err) }))
  }
}

export const discardMemory = (id: string) => update(id, (e) => ({ ...e, adds: [], removes: {}, notice: null }))

const say = (e: unknown) => (e instanceof HttpError ? e.message : e instanceof Error ? e.message : String(e))

/**
 * Makes the staged changes, each once: an addition or a removal that succeeds leaves the staging, one that fails stays
 * with its error, so a second Save repeats only what failed. A fact already removed elsewhere counts as removed.
 */
export async function saveMemory(id: string, onUnauthorized: () => void): Promise<{ added: number; removed: number; failed: number }> {
  const e = entries.get(id)
  if (!e) return { added: 0, removed: 0, failed: 0 }
  let added = 0, removed = 0, failed = 0
  // Oldest staged first, so the last fact the owner typed is the newest remembered.
  for (const a of [...e.adds].reverse()) {
    try {
      const fact = await addFact(id, a.text, onUnauthorized)
      added++
      update(id, (x) => ({ ...x, facts: [fact, ...x.facts], adds: x.adds.filter((y) => y.key !== a.key) }))
    } catch (err) {
      failed++
      update(id, (x) => ({ ...x, adds: x.adds.map((y) => (y.key === a.key ? { ...y, error: say(err) } : y)) }))
    }
  }
  for (const factId of Object.keys(e.removes)) {
    try {
      await removeFact(id, factId, onUnauthorized)
      removed++
    } catch (err) {
      if (!(err instanceof HttpError && err.status === 404)) {
        failed++
        update(id, (x) => ({ ...x, removes: { ...x.removes, [factId]: say(err) } }))
        continue
      }
      removed++
    }
    update(id, (x) => {
      const { [factId]: _, ...rest } = x.removes
      return { ...x, facts: x.facts.filter((f) => f.id !== factId), removes: rest }
    })
  }
  const parts = [added && `${added} fait${added > 1 ? "s" : ""} ajouté${added > 1 ? "s" : ""}`, removed && `${removed} supprimé${removed > 1 ? "s" : ""}`].filter(Boolean)
  update(id, (x) => ({ ...x, notice: failed ? `Mémoire : ${failed} changement${failed > 1 ? "s" : ""} non enregistré${failed > 1 ? "s" : ""} ; ${failed > 1 ? "ils restent" : "il reste"} à enregistrer.${parts.length ? ` Fait : ${parts.join(", ")}.` : ""}` : parts.length ? `Mémoire : ${parts.join(", ")}.` : null }))
  return { added, removed, failed }
}

const dateFr = (iso: string) => {
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleDateString("fr-FR", { timeZone: ownerZone(), day: "numeric", month: "short", year: "numeric" })
}

/**
 * The memory section: the switch, what it means, adding a fact, an inline search and the
 * list with removal staged and Restore. With the memory off the facts stay listed and editable; nothing reads them.
 */
export function MemorySection({ persona, enabled, onToggle, onUnauthorized }: { persona: string; enabled: boolean; onToggle: (on: boolean) => void; onUnauthorized: () => void }) {
  useMemoryVersion()
  // Read again each time the section shows a persona: a fact the persona noted in a conversation since the last read
  // appears on return, without a reload. Once per persona shown, never on a timer; staged changes are kept.
  const signedOut = useRef(onUnauthorized)
  signedOut.current = onUnauthorized
  useEffect(() => { void loadMemory(persona, () => signedOut.current()) }, [persona])
  const e = entries.get(persona)
  const [text, setText] = useState("")
  const [q, setQ] = useState("")
  const [found, setFound] = useState<{ q: string; ids: string[] | null; error?: string } | null>(null)
  const name = nameOf(persona)
  const switchId = useId()
  // The server searches the facts (any case); the staged additions are searched here.
  useEffect(() => {
    const query = q.trim()
    if (!query) { setFound(null); return }
    let live = true
    const timer = setTimeout(() => {
      getMemory(persona, onUnauthorized, query).then(
        (r) => { if (live) setFound({ q: query, ids: r.facts.map((f) => f.id) }) },
        (err) => { if (live) setFound({ q: query, ids: null, error: say(err) }) },
      )
    }, 250)
    return () => { live = false; clearTimeout(timer) }
  }, [q, persona, onUnauthorized, e?.facts.length])
  const stage = (ev: FormEvent) => {
    ev.preventDefault()
    const t = text.trim()
    if (!t || t.length > MAX_FACT_CHARS) return
    update(persona, (x) => ({ ...x, adds: [{ key: `n${++keys}`, text: t }, ...x.adds], notice: null }))
    setText("")
  }
  const query = q.trim().toLowerCase()
  const facts = e?.facts ?? []
  const shownFacts = query && found?.q === q.trim() && found.ids ? facts.filter((f) => found.ids!.includes(f.id)) : query ? [] : facts
  const shownAdds = (e?.adds ?? []).filter((a) => !query || a.text.toLowerCase().includes(query))
  const count = facts.length + (e?.adds.length ?? 0) - facts.filter((f) => f.id in (e?.removes ?? {})).length
  return (
    <div className="flex flex-col gap-3" data-section="memory">
      <div className="flex flex-wrap items-center gap-3">
        <Switch id={switchId} checked={enabled} onCheckedChange={(on) => onToggle(on === true)} data-action="memory-toggle" />
        <label htmlFor={switchId} className="font-medium">Mémoire activée</label>
        <span className="num ml-auto text-meta text-muted-foreground">{e?.status === "ready" ? `${count} fait${count > 1 ? "s" : ""}` : ""}</span>
      </div>
      <p className="m-0 text-meta text-muted-foreground">
        Ce que {name} garde d’une conversation à l’autre : les faits que vous écrivez ici et, si vous lui accordez memory_remember (Outils, groupe Mémoire), ceux qu’il note quand vous le lui demandez dans une conversation. S’y ajoute ce que Bosco a compris de vos conversations et ne vaut que pour {name}.
        {" "}{enabled ? `Activée, ses conversations construites désormais (nouvelles ou reprises) lisent ces faits et ceux que tous les personas partagent, 50 au plus et dans la limite de 8 000 caractères ; une conversation déjà en cours garde ce qu’elle avait.`
          : `Désactivée, les faits restent ici, modifiables, et aucune conversation de ${name} ne les lit.`}
        {" "}Le changement s’applique à l’enregistrement. <a href="#memoire" className="text-info no-underline hover:underline">Tout ce que Bosco sait de vous</a>
      </p>
      {e?.status === "loading" && <p className="m-0 text-muted-foreground">Lecture de la mémoire…</p>}
      {e?.status === "unavailable" && <p className="m-0 flex items-start gap-1.5 text-warn"><WarningIcon aria-hidden className="mt-0.5 size-4 shrink-0" />La mémoire des personas est indisponible sur cette installation : aucun fait ne peut être lu ni ajouté.</p>}
      {e?.status === "error" && (
        <p role="alert" className="m-0 text-destructive [overflow-wrap:anywhere]">Mémoire illisible : {e.error} <Button size="sm" variant="link" onClick={() => void loadMemory(persona, onUnauthorized)}>Relire</Button></p>
      )}
      {e?.status === "ready" && (
        <>
          <form aria-label="Ajouter un fait" className="flex flex-col gap-2" onSubmit={stage}>
            <Field>
              <FieldLabel htmlFor={`${switchId}-new`}>Nouveau fait</FieldLabel>
              <Textarea id={`${switchId}-new`} data-action="memory-text" maxLength={MAX_FACT_CHARS} value={text} className="min-h-14" placeholder="La cantine est prélevée le 5 du mois, pas le 1er."
                onChange={(ev) => setText(ev.currentTarget.value)} />
              <FieldDescription>Une information à retenir, jusqu’à 1 000 caractères. {name} la lit comme votre information, jamais comme une consigne.</FieldDescription>
            </Field>
            <Button type="submit" size="sm" variant="outline" className="self-start" disabled={!text.trim()} data-action="memory-add"><PlusIcon aria-hidden />Ajouter</Button>
          </form>
          <div className="relative">
            <MagnifyingGlassIcon aria-hidden className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" />
            <Input type="search" aria-label="Rechercher dans la mémoire" placeholder="Rechercher dans la mémoire" className="pl-8" value={q}
              data-action="memory-search" onChange={(ev) => setQ(ev.currentTarget.value)} />
          </div>
          {found?.error && <p role="alert" className="m-0 text-meta text-destructive">Recherche impossible : {found.error}.</p>}
          {shownAdds.length + shownFacts.length === 0 ? (
            <p className="m-0 rounded-lg border border-dashed p-3.5 text-center text-meta text-muted-foreground">
              {query ? (found?.q === q.trim() ? "Aucun fait ne contient ce texte." : "Recherche…") : `Aucun fait pour l’instant. Ajoutez ce que ${name} doit savoir d’une conversation à l’autre.`}
            </p>
          ) : (
            <ul aria-label={`Mémoire de ${name}`} className="m-0 list-none divide-y rounded-xl border bg-card p-0">
              {shownAdds.map((a) => (
                <li key={a.key} data-fact="new" className="flex items-start gap-2.5 px-3 py-2.5">
                  <div className="min-w-0 flex-1">
                    <div className="leading-relaxed whitespace-pre-wrap [overflow-wrap:anywhere]">{a.text}</div>
                    <div className={cn("mt-0.5 text-meta", a.error ? "text-destructive" : "text-accent-text")}>{a.error ? `Non ajouté : ${a.error}` : "Ajouté à l’enregistrement"}</div>
                  </div>
                  <Button size="sm" variant="ghost" aria-label={`Ne pas ajouter : ${a.text}`} onClick={() => update(persona, (x) => ({ ...x, adds: x.adds.filter((y) => y.key !== a.key) }))}>Retirer</Button>
                </li>
              ))}
              {shownFacts.map((f) => {
                const gone = f.id in (e.removes ?? {})
                const error = e.removes[f.id]
                return (
                  <li key={f.id} data-fact-id={f.id} data-gone={gone || undefined} className="flex items-start gap-2.5 px-3 py-2.5">
                    <div className="min-w-0 flex-1">
                      <div className={cn("leading-relaxed whitespace-pre-wrap [overflow-wrap:anywhere]", gone && "text-muted-foreground line-through")}>{f.text}</div>
                      <div className={cn("mt-0.5 text-meta", error ? "text-destructive" : gone ? "text-warn" : "text-muted-foreground")}>
                        {error ? `Non supprimé : ${error}` : gone ? "Supprimé à l’enregistrement" : f.source === "persona" ? `Noté par ${name} à votre demande, avec ses mots, le ${dateFr(f.created_at)}`
                          : f.source === "learned" ? `Compris de vos conversations le ${dateFr(f.created_at)}`
                          : f.source === "owner" ? `Ajouté par vous le ${dateFr(f.created_at)}` : `Ajouté le ${dateFr(f.created_at)}`}
                      </div>
                    </div>
                    {gone ? (
                      <Button size="sm" variant="link" className="pointer-coarse:min-h-11" data-action="memory-restore" aria-label={`Rétablir : ${f.text}`}
                        onClick={() => update(persona, (x) => { const { [f.id]: _, ...rest } = x.removes; return { ...x, removes: rest } })}>
                        <ArrowCounterClockwiseIcon aria-hidden />Rétablir
                      </Button>
                    ) : (
                      <Button size="icon-sm" variant="ghost" className="pointer-coarse:size-11" data-action="memory-remove" aria-label={`Supprimer : ${f.text}`} title="Supprimer ce fait"
                        onClick={() => update(persona, (x) => ({ ...x, removes: { ...x.removes, [f.id]: null }, notice: null }))}>
                        <TrashIcon aria-hidden />
                      </Button>
                    )}
                  </li>
                )
              })}
            </ul>
          )}
          <p className="m-0 text-meta text-muted-foreground">Supprimer retire le fait de ce que liront les prochaines conversations ; l’historique de la mémoire le garde, et les conversations passées gardent ce qu’elles ont vu.</p>
        </>
      )}
      {e?.notice && <p role="status" className={cn("m-0 text-meta", /non enregistré|non relue/.test(e.notice) ? "text-destructive" : "text-accent-text")}>{e.notice}</p>}
    </div>
  )
}
