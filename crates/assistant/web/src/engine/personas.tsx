import { ownerZone } from "./owner-zone"
import { RestartNote } from "./restart"
import { useCallback, useEffect, useId, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react"
import { BrainIcon, ArrowCounterClockwiseIcon, ChatsCircleIcon, CheckCircleIcon, ClockCountdownIcon, FileTextIcon, InfoIcon, LockSimpleIcon, PlugsConnectedIcon, PlusIcon, WarningIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { HttpError, type SessionListEntry } from "@withnav/chat"
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Checkbox } from "@/components/ui/checkbox"
import { Field, FieldDescription, FieldError, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { NativeSelect, NativeSelectOptGroup, NativeSelectOption } from "@/components/ui/native-select"
import { Switch } from "@/components/ui/switch"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { Textarea } from "@/components/ui/textarea"
import { Markdown } from "../lib/markdown"
import { Callout, Loading } from "../ui"
import { useHashArg } from "../app"
import { EngineError, getAutoTasks, personaChanges, type AutoTasksStatus, type PersonaChange } from "./api"
import {
  assistantSessionClient, getDefinition, listPersonas, personaModels, putDefinition, type NotInService,
  type DefinitionGroup, type DefinitionServer, type DefinitionView, type Readers,
} from "./conversation-client"
import { DEFAULT_PERSONA, PersonaAvatar, openConversation } from "./persona"
import { nameOf, setName, setNames } from "./persona-names"
import { CREATE, CreatePersona } from "./persona-create"
import { DeleteSection, PauseSection, PersonaChanges } from "./persona-lifecycle"
import { OFFER_DECLINED, PersonaOffers, declinedElsewhere, forgetChosen, useChosenRights } from "./persona-offers"
import { answerPersonaUpdate } from "./conversation-client"
import { DEFINITION_SAVED } from "./persona-drafts"
import { WorkflowTools } from "./persona-workflow-tools"
import { MemorySection, discardMemory, memoryDirty, saveMemory, useMemoryVersion } from "./persona-memory"
import { MEMORY_HREF } from "./memory"
import {
  changed, draftOf, editOf, fieldsFr, groupState, limitError, readLimitInput, serverState, serverToolEnabled, serverTools, toggleGroup, toggleServer, toggleServerTool, toggleTool, wholeAllowed,
  MAX_NAME_CHARS, type Draft, type DraftField, type GroupState, type Named, type ServerDraft,
} from "./persona-draft"

/** One persona's editor state: the definition as last read or saved, the owner's draft on it, and what happened last. */
type Entry =
  | { status: "loading" }
  | { status: "error"; error: string }
  | { status: "ready"; view: DefinitionView; base: Draft; draft: Draft; notice: Notice | null; saving: boolean }

type Notice =
  | { kind: "saved"; at: Date; now: DraftField[]; next: DraftField[]; refused: NotInService[] }
  | { kind: "changed" }
  | { kind: "invalid"; field: string; message: string }
  | { kind: "failed"; message: string }

// The drafts outlive the screen: an owner who opens a conversation, or another persona, and comes back finds the edit
// where it was. They go with the page; a reload asks first (beforeunload) while one is unsaved.
const entries = new Map<string, Entry>()
const listeners = new Set<() => void>()
let version = 0
const store = {
  get: (id: string) => entries.get(id),
  set(id: string, entry: Entry) { entries.set(id, entry); version++; listeners.forEach((l) => l()) },
  update(id: string, f: (e: Extract<Entry, { status: "ready" }>) => Entry) {
    const e = entries.get(id)
    if (e?.status === "ready") store.set(id, f(e))
  },
  subscribe(l: () => void) { listeners.add(l); return () => { listeners.delete(l) } },
}
const useStoreVersion = () => useSyncExternalStore(store.subscribe, () => version, () => 0)
const has = (d: Draft, tool: string) => Object.values(d.groups).some((g) => g.granted.includes(tool))
const dirtyOf = (e: Entry | undefined) => (e?.status === "ready" ? changed(e.base, e.draft) : [])
/** Every unsaved change of a persona: its definition's fields, and « memory » for staged facts too. */
const unsavedOf = (id: string): DraftField[] => {
  const fields = dirtyOf(store.get(id))
  return memoryDirty(id) && !fields.includes("memory") ? [...fields, "memory"] : fields
}

const message = (e: unknown) => (e instanceof Error ? e.message : String(e))

/** A refused read, in the owner's words. */
function readError(e: unknown) {
  if (e instanceof HttpError && e.reason === "definition_unreadable") return `Le fichier de définition est illisible : ${e.message}. Bosco garde la définition qu’il applique.`
  if (e instanceof HttpError && e.status === 403) return "Réservé au navigateur appairé du propriétaire."
  return message(e)
}

async function load(id: string, onUnauthorized: () => void) {
  if (entries.get(id)?.status !== "ready") store.set(id, { status: "loading" })
  try {
    const view = await getDefinition(id, onUnauthorized)
    const kept = entries.get(id)
    // An unsaved draft stays as it is, on the revision it was made on: reading again never overwrites the owner's work.
    if (kept?.status === "ready" && changed(kept.base, kept.draft).length > 0) return
    const base = draftOf(view)
    store.set(id, { status: "ready", view, base, draft: base, notice: null, saving: false })
  } catch (e) {
    if (entries.get(id)?.status !== "ready") store.set(id, { status: "error", error: readError(e) })
  }
}

// A draft saved from a conversation changed a persona's file: an editor already read is read again, which keeps an
// unsaved draft of the owner's as it is (see `load`).
if (typeof window !== "undefined") window.addEventListener(DEFINITION_SAVED, (e) => {
  const id = (e as CustomEvent<string>).detail
  if (typeof id === "string" && entries.has(id)) void load(id, () => {})
})

// Rights he declines after « Choisir »: what the offer had ticked is unticked, his own boxes stay.
if (typeof window !== "undefined") window.addEventListener(OFFER_DECLINED, (e) => {
  const { persona, ticked } = (e as CustomEvent<{ persona: string; ticked: string[] }>).detail
  store.update(persona, (x) => {
    const groups = Object.fromEntries(Object.entries(x.draft.groups).map(([id, g]) =>
      [id, g.whole ? g : { whole: false, granted: g.granted.filter((n) => !ticked.includes(n)) }]))
    return { ...x, draft: { ...x.draft, groups } }
  })
})

type Listed = { id: string; name?: string; paused?: boolean }
type Roster = { status: "loading" } | { status: "ready"; list: Listed[] } | { status: "error"; error: string }

/**
 * Personas: each persona's definition file. The list on the left; on the right
 * the identity and role (Markdown, with a preview), the model, the rights by group, the MCP grants and the working
 * folder. Edits wait for Save, which names the revision they were made on. Creating a persona, pausing it, deleting it
 * and restoring a built-in one act at once, each apart from Save (persona-create.tsx, persona-lifecycle.tsx).
 */
export function EnginePersonas({ onUnauthorized }: { onUnauthorized: () => void }) {
  const arg = useHashArg()
  const [roster, setRoster] = useState<Roster>({ status: "loading" })
  const [changes, setChanges] = useState<PersonaChange[]>([])
  useStoreVersion()
  const readChanges = useCallback(async () => {
    try {
      setChanges(await personaChanges())
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) onUnauthorized()
    }
  }, [onUnauthorized])
  const live = useRef(true)
  const readRoster = useCallback(async () => {
    try {
      const list = await listPersonas(onUnauthorized) as Listed[]
      if (!live.current) return
      setNames(list)
      setRoster({ status: "ready", list })
      for (const { id } of list) void load(id, onUnauthorized)
    } catch (e) {
      if (live.current) setRoster({ status: "error", error: message(e) })
    }
  }, [onUnauthorized])
  useEffect(() => {
    live.current = true
    void readRoster()
    void readChanges()
    return () => { live.current = false }
  }, [readRoster, readChanges])
  useEffect(() => {
    const warn = (e: BeforeUnloadEvent) => {
      if ([...entries.keys()].some((id) => unsavedOf(id).length > 0)) e.preventDefault()
    }
    window.addEventListener("beforeunload", warn)
    return () => window.removeEventListener("beforeunload", warn)
  }, [])
  if (roster.status === "loading") return <div className="p-6"><Loading rows={3} label="Lecture des personas" /></div>
  if (roster.status === "error") return (
    <div className="p-6"><Callout tone="bad" title="Personas illisibles"><p className="m-0 [overflow-wrap:anywhere]">{roster.error}</p></Callout></div>
  )
  const ids = roster.list.map((p) => p.id)
  const paused = new Set(roster.list.filter((p) => p.paused).map((p) => p.id))
  // « #personas/<id> », or « #personas/<id>/outils » to open that persona at its rights, as the conversation's tool count links.
  const [wanted, place] = arg.split("/")
  const creating = wanted === CREATE
  const picked = ids.includes(wanted) ? wanted : ids.includes(DEFAULT_PERSONA) ? DEFAULT_PERSONA : ids[0]
  return (
    <div className="@container flex min-h-full flex-[1_0_auto] flex-col">
      <PersonaChanges changes={changes} onChanged={() => { void readRoster(); void readChanges() }} onUnauthorized={onUnauthorized} />
      <div className="flex min-w-0 flex-1 @max-[40rem]:flex-col">
        {/* On a phone the roster is one row that scrolls to the persona shown: the link has its own row, always in sight. */}
        <OwnerMemoryLink className="border-b @min-[40rem]:hidden" />
        <nav aria-label="Personas" className="flex w-64 shrink-0 flex-col gap-1 border-r bg-sidebar/60 p-2.5 @max-[40rem]:w-full @max-[40rem]:flex-row @max-[40rem]:gap-2 @max-[40rem]:overflow-x-auto @max-[40rem]:border-r-0 @max-[40rem]:border-b">
          <OwnerMemoryLink className="@max-[40rem]:hidden" />
          <h2 className="m-0 flex items-center px-2 pt-1 pb-2 text-[11px] font-medium tracking-wider text-muted-foreground uppercase @max-[40rem]:hidden">
            Personas<span className="num ml-auto font-normal tracking-normal normal-case">{ids.length}</span>
          </h2>
          {ids.map((id) => <RosterItem key={id} id={id} current={!creating && id === picked} paused={paused.has(id)} />)}
          <a href={`#personas/${CREATE}`} aria-current={creating ? "page" : undefined}
            className={cn("flex min-h-11 shrink-0 items-center gap-2.5 rounded-lg border border-dashed px-2.5 py-2 font-medium text-foreground no-underline hover:bg-foreground/5", creating && "bg-card shadow-xs")}>
            <PlusIcon aria-hidden className="size-4 shrink-0" />Créer un persona
          </a>
          <p className="m-0 px-2 pt-3 text-meta text-muted-foreground @max-[40rem]:hidden">Chaque persona est un fichier de définition.</p>
        </nav>
        {creating ? <CreatePersona ids={ids} onUnauthorized={onUnauthorized} onCreated={() => { void readRoster(); void readChanges() }} /> : picked ? <Editor key={picked} persona={picked} atRights={wanted === picked && place === "outils"} onUnauthorized={onUnauthorized}
          paused={paused.has(picked)} onRenamed={() => setRoster((r) => ({ ...r }))}
          onPaused={(on) => setRoster((r) => (r.status === "ready" ? { ...r, list: r.list.map((p) => (p.id === picked ? { ...p, paused: on } : p)) } : r))}
          onDeleted={() => { entries.delete(picked); discardMemory(picked); location.hash = "#personas"; void readRoster(); void readChanges() }} /> : (
          <div className="p-6 text-muted-foreground">Aucun persona servi par Bosco.</div>
        )}
      </div>
    </div>
  )
}

/** To all that Bosco knows of the owner, whichever persona reads it. */
function OwnerMemoryLink({ className }: { className?: string }) {
  return (
    <a href={MEMORY_HREF} data-action="owner-memory" className={cn("flex min-h-11 shrink-0 items-center gap-2.5 rounded-lg px-2.5 py-2 font-medium text-foreground no-underline hover:bg-foreground/5", className)}>
      <BrainIcon aria-hidden className="size-4 shrink-0" />Ce que Bosco sait de vous
    </a>
  )
}

function grantedCount(view: DefinitionView, d: Draft) {
  const native = view.tools.reduce((n, g) => {
    const gd = d.groups[g.id]
    return n + (gd ? (gd.whole ? g.tools.filter((t) => t.available).length : gd.granted.length) : 0)
  }, 0)
  // A whole server counts what it offers now, at least one while that is unknown.
  const mcp = view.mcp.servers.reduce((n, s) => {
    const sd = d.mcp[s.id]
    return n + (!sd ? 0 : sd.whole ? Math.max(s.offered?.length ?? 1, 1) : sd.tools.length)
  }, 0)
  return { native, mcp }
}

/** Scrolls `el`'s roster horizontally just enough to show it; nothing else moves. */
function revealSideways(el: HTMLElement) {
  const roster = el.closest("nav")
  if (!roster) return
  const r = el.getBoundingClientRect(), n = roster.getBoundingClientRect()
  const delta = r.right > n.right ? r.right - n.right : r.left < n.left ? r.left - n.left : 0
  if (delta !== 0) roster.scrollTo?.({ left: roster.scrollLeft + delta })
}

function RosterItem({ id, current, paused }: { id: string; current: boolean; paused: boolean }) {
  useMemoryVersion()
  const e = store.get(id)
  const dirty = unsavedOf(id).length > 0
  const view = e?.status === "ready" ? e.view : null
  const forced = !!view && (view.model.assignment !== null || view.model.host_override !== null)
  const counts = e?.status === "ready" ? grantedCount(e.view, e.draft) : null
  // On a phone the roster is one row: the persona shown is brought into it sideways, once each time it becomes the one
  // shown. Only the roster scrolls, never the page: an inline ref's scrollIntoView ran on every render and pulled the
  // page back up from « Droits (outils) » the conversation's tool count had opened (Chromium, 1440×920, 2026-12).
  const ref = useRef<HTMLAnchorElement>(null)
  useEffect(() => { if (current && ref.current) revealSideways(ref.current) }, [current])
  return (
    <a ref={ref} href={`#personas/${encodeURIComponent(id)}`} aria-current={current ? "page" : undefined}
      className={cn("flex min-h-11 shrink-0 items-start gap-2.5 rounded-lg border border-transparent px-2.5 py-2 text-foreground no-underline hover:bg-foreground/5 @max-[40rem]:w-52 @max-[40rem]:border-border @max-[40rem]:bg-card",
        current && "border-border bg-card shadow-xs hover:bg-card")}>
      <PersonaAvatar persona={id} size="sm" />
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="flex items-center gap-1.5">
          <span className="font-semibold">{nameOf(id)}</span>
          {dirty && <><span aria-hidden title="Modifications non enregistrées" className="size-1.5 rounded-full bg-warn" /><span className="sr-only">, modifications non enregistrées</span></>}
        </span>
        {view && (
          <span className="flex min-w-0 items-center gap-1 font-mono text-[11px] text-muted-foreground">
            {forced && <LockSimpleIcon aria-label="imposé par la configuration" className="size-3 shrink-0 text-warn" />}
            <span className="truncate">{view.model.effective ?? "aucun modèle"}</span>
          </span>
        )}
        {paused && <span className="text-meta font-medium text-warn">En pause</span>}
        {counts && <span className="text-meta text-muted-foreground">{counts.native === 0 && counts.mcp === 0 ? "Aucun outil" : `${counts.native} outil${counts.native > 1 ? "s" : ""}${counts.mcp ? ` · ${counts.mcp} MCP` : ""}`}</span>}
        {e?.status === "error" && <span className="text-meta text-destructive">Illisible</span>}
      </span>
    </a>
  )
}

const ROLE_HINT = "Le contrat du persona : le premier message système de ses conversations. Les règles propres à Bosco (vous demander avant une action importante) s’ajoutent à part et ne se modifient pas ici."
const AUTO_TASKS_TEXT = "Activé : ce persona travaille seul sur les tâches ordinaires qui lui sont confiées par vous ou par le Coordinateur. Chaque tâche lance un tour de modèle sans vous, qui peut être facturé. Une tâche créée par un workflow ne démarre seule que si son workflow approuvé l’a demandé ; sinon elle se lance à la main."

/** Which section a refused field belongs to: `/tools/files` to the rights, `/role` to the identity… */
const sectionOf = (field: string) => {
  const section = field.split("/").filter(Boolean)[0] ?? ""
  return section.startsWith("auto_tasks") ? "auto_tasks" : section
}

function Editor({ persona, atRights, paused, onPaused, onDeleted, onRenamed, onUnauthorized }: {
  persona: string; atRights?: boolean; paused: boolean; onPaused: (paused: boolean) => void; onDeleted: () => void; onRenamed: () => void; onUnauthorized: () => void
}) {
  useStoreVersion()
  useMemoryVersion()
  const e = store.get(persona)
  // Opened at its rights: once the definition is shown, scroll to « Droits (outils) » and give it the keyboard focus,
  // once per arrival; a plain visit to the persona moves nothing.
  const ready = e?.status === "ready"
  const brought = useRef(false)
  useEffect(() => {
    if (!atRights) { brought.current = false; return }
    if (!ready || brought.current) return
    const heading = document.getElementById("pz-h-rights")
    if (!heading) return
    brought.current = true
    heading.scrollIntoView?.({ block: "start" })
    heading.focus({ preventScroll: true })
  }, [atRights, ready])
  const [models, setModels] = useState<{ name: string; gateway?: string; provider_group?: string }[] | null>(null)
  const [conversations, setConversations] = useState<SessionListEntry[] | null>(null)
  const [autoStatus, setAutoStatus] = useState<AutoTasksStatus | null>(null)
  const autoSwitch = useId()
  const onlySwitch = useId()
  const autoConcurrentId = useId()
  const autoHourId = useId()
  const autoConcurrentErrorId = useId()
  const autoHourErrorId = useId()
  const refreshAutoStatus = useCallback(async () => {
    try {
      setAutoStatus(await getAutoTasks())
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) onUnauthorized()
    }
  }, [onUnauthorized])
  useEffect(() => {
    let live = true
    personaModels(persona, onUnauthorized).then((m) => { if (live) setModels(m) }, () => { if (live) setModels([]) })
    assistantSessionClient(persona, onUnauthorized).list().then((c) => { if (live) setConversations(c.filter((r) => !r.parent_session_id)) }, () => {})
    return () => { live = false }
  }, [persona, onUnauthorized])
  useEffect(() => {
    setAutoStatus(null)
    void refreshAutoStatus()
  }, [persona, refreshAutoStatus])
  // « Choisir » on an offer of new rights: ticked here once, saved only by him.
  const chosen = useChosenRights(persona)
  const edit = useCallback((f: (d: Draft) => Draft) => store.update(persona, (x) => {
    const draft = f(x.draft)
    // A box he changes himself is his from then on, not the offer's.
    if (chosen?.ticked) chosen.ticked = chosen.ticked.filter((n) => has(x.draft, n) === has(draft, n))
    return { ...x, draft, notice: x.notice?.kind === "saved" || x.notice?.kind === "invalid" ? null : x.notice }
  }), [persona, chosen])
  useEffect(() => {
    const entry = store.get(persona)
    if (!chosen || chosen.ticked || entry?.status !== "ready") return
    const added: string[] = []
    const groups = { ...entry.draft.groups }
    for (const g of entry.view.tools) {
      const gd = groups[g.id] ?? { whole: false, granted: [] }
      const add = g.tools.map((t) => t.name).filter((n) => chosen.tools.includes(n) && !gd.whole && !gd.granted.includes(n))
      if (add.length === 0) continue
      groups[g.id] = { whole: false, granted: [...gd.granted, ...add] }
      added.push(...add)
    }
    chosen.ticked = added
    store.update(persona, (x) => ({ ...x, draft: { ...x.draft, groups } }))
  }, [chosen, ready, persona])

  if (!e || e.status === "loading") return <div className="min-w-0 flex-1 p-6"><Loading rows={4} label={`Lecture de ${nameOf(persona)}`} /></div>
  if (e.status === "error") return (
    <div className="min-w-0 flex-1 p-6">
      <Alert variant="destructive"><WarningIcon aria-hidden /><AlertTitle>Définition de {nameOf(persona)} illisible</AlertTitle><AlertDescription className="[overflow-wrap:anywhere]">{e.error}</AlertDescription></Alert>
      <Button variant="outline" className="mt-3" onClick={() => void load(persona, onUnauthorized)}>Relire</Button>
    </div>
  )
  const { view, base, draft, notice, saving } = e
  const definitionDirty = changed(base, draft)
  const dirty = unsavedOf(persona)
  const invalid = notice?.kind === "invalid" ? sectionOf(notice.field) : null
  const autoEntry = autoStatus?.personas.find((entry) => entry.persona === persona)
  const concurrentLimit = autoEntry?.concurrent ?? autoStatus?.per_persona
  const hourlyLimit = autoEntry?.per_hour ?? autoStatus?.per_hour
  const autoStatusLine = autoStatus && autoEntry
    ? `En cours : ${autoEntry.running} sur ${concurrentLimit} · lancées cette heure : ${autoEntry.started_this_hour} sur ${hourlyLimit}${autoEntry.paused ? " · en pause" : ""}${autoEntry.served ? "" : " · non servi par cette instance"}`
    : null
  const invalidField = notice?.kind === "invalid" ? notice.field.replace(/^\//, "") : null
  const concurrentError = limitError(draft.autoConcurrent)
  const hourlyError = limitError(draft.autoPerHour)
  const invalidLimit = concurrentError
    ? { field: "auto_tasks_concurrent" as const, message: concurrentError }
    : hourlyError
      ? { field: "auto_tasks_per_hour" as const, message: hourlyError }
      : null
  const limitRefusal = (field: "auto_tasks_concurrent" | "auto_tasks_per_hour") => {
    const local = field === "auto_tasks_concurrent" ? concurrentError : hourlyError
    if (local) return local
    return invalidField === field && notice?.kind === "invalid" ? notice.message : null
  }
  const concurrentRefusal = limitRefusal("auto_tasks_concurrent")
  const hourlyRefusal = limitRefusal("auto_tasks_per_hour")

  const save = async () => {
    if (invalidLimit) {
      store.update(persona, (x) => ({
        ...x,
        saving: false,
        notice: { kind: "invalid", field: `/${invalidLimit.field}`, message: invalidLimit.message },
      }))
      return
    }
    store.update(persona, (x) => ({ ...x, saving: true }))
    // The definition and the memory are saved apart: what one refuses does not undo the other, and only what failed
    // stays to be saved again.
    if (definitionDirty.length > 0) await saveDefinition()
    if (memoryDirty(persona)) await saveMemory(persona, onUnauthorized)
    await refreshAutoStatus()
    store.update(persona, (x) => ({ ...x, saving: false }))
  }
  const saveDefinition = async () => {
    if (invalidLimit) return
    try {
      if (await declinedElsewhere(persona, onUnauthorized)) {
        const said = "ces nouveaux droits ont été refusés dans une autre page : ils sont décochés. Vérifiez, puis enregistrez à nouveau"
        store.update(persona, (x) => ({ ...x, saving: true, notice: { kind: "failed", message: said } }))
        return
      }
      const saved: Awaited<ReturnType<typeof putDefinition>> & Named = await putDefinition(persona, editOf(view, draft), onUnauthorized)
      const next = draftOf(saved)
      setName(persona, saved.name)
      onRenamed()
      // Saved after « Choisir »: what he left unticked is declined, not asked again.
      if (chosen) {
        forgetChosen(persona)
        const left = chosen.tools.filter((n) => !saved.tools.some((g) => g.tools.some((t) => t.name === n && t.granted)))
        if (left.length > 0) await answerPersonaUpdate(persona, { revision: saved.revision, take: false, tools: left }, onUnauthorized).catch(() => {})
        window.dispatchEvent(new CustomEvent(DEFINITION_SAVED, { detail: persona }))
      }
      store.set(persona, { status: "ready", view: saved, base: next, draft: next, saving: true,
        notice: { kind: "saved", at: new Date(), now: saved.applied?.now ?? [], next: saved.applied?.next_message ?? [], refused: saved.not_in_service ?? [] } })
    } catch (err) {
      const n: Notice = err instanceof HttpError && err.reason === "definition_changed" ? { kind: "changed" }
        : err instanceof HttpError && err.reason === "definition_invalid" ? { kind: "invalid", field: diagnosticPath(err.body), message: err.message }
          : err instanceof HttpError && err.reason === "definition_unreadable" ? { kind: "failed", message: `le fichier sur le disque n’est plus une définition valide (${err.message})` }
            : { kind: "failed", message: message(err) }
      store.update(persona, (x) => ({ ...x, saving: true, notice: n }))
    }
  }
  const discard = () => { forgetChosen(persona); store.update(persona, (x) => ({ ...x, draft: x.base, notice: null })); discardMemory(persona) }
  const reread = async () => {
    // The owner chose to drop the edit made on a revision the file has left.
    store.update(persona, (x) => ({ ...x, draft: x.base }))
    await load(persona, onUnauthorized)
  }

  return (
    <article aria-labelledby="pz-name" className="min-w-0 flex-1 px-7 pb-12 @max-[40rem]:px-4">
      {dirty.length > 0 && (
        <div role="region" aria-label="Modifications non enregistrées"
          className="sticky top-0 z-10 -mx-3.5 flex flex-wrap items-center gap-x-3.5 gap-y-2 rounded-b-xl bg-foreground px-3.5 py-2.5 text-background @max-[40rem]:-mx-4">
          <span className="flex min-w-0 flex-[1_1_14rem] items-center gap-2.5">
            <InfoIcon aria-hidden className="size-4 shrink-0" />
            <span><strong className="font-semibold">Modifications non enregistrées</strong><span className="opacity-75"> · {capital(fieldsFr(dirty))}</span></span>
          </span>
          <span className="ml-auto flex flex-wrap gap-2 @max-[40rem]:w-full">
            <Button variant="outline" disabled={saving} onClick={discard} className="border-background/45 bg-transparent text-background hover:bg-background/10 hover:text-background @max-[40rem]:min-h-11 @max-[40rem]:flex-1">Abandonner</Button>
            <Button disabled={saving} onClick={() => void save()} className="bg-background text-foreground hover:bg-background/90 @max-[40rem]:min-h-11 @max-[40rem]:flex-1">{saving ? "Enregistrement…" : "Enregistrer"}</Button>
          </span>
        </div>
      )}

      <header className="flex flex-wrap items-end gap-x-4 gap-y-2.5 pt-6 pb-4">
        <div className="flex min-w-0 flex-[1_1_14rem] flex-col gap-1.5">
          <div className="flex items-center gap-2.5">
            <PersonaAvatar persona={persona} />
            <h1 id="pz-name" className="m-0 font-heading text-title font-semibold tracking-tight">{nameOf(persona)}</h1>
          </div>
          <p className="m-0 flex min-w-0 items-center gap-1.5 text-muted-foreground"><FileTextIcon aria-hidden className="size-3.5 shrink-0" /><span className="font-mono text-meta [overflow-wrap:anywhere]">{view.file}</span></p>
        </div>
        <Button variant="outline" onClick={() => openConversation(persona, null)}><ChatsCircleIcon aria-hidden />Ouvrir sa conversation</Button>
      </header>

      <div className="flex flex-col gap-2.5 pb-2">
        <PersonaOffers persona={persona} onUnauthorized={onUnauthorized} />
        <NoticeView notice={notice} file={view.file} onReread={() => void reread()} />
        {view.pending_restart.length > 0 && (
          <Alert><ClockCountdownIcon aria-hidden /><AlertTitle>Le fichier a été modifié hors de cette page</AlertTitle>
            <AlertDescription>Il contient : {fieldsFr(view.pending_restart)}. Bosco applique encore la version d’avant. <RestartNote /></AlertDescription></Alert>
        )}
      </div>

      <Section id="pz-h-id" title="Identité et rôle" invalid={invalid === "name" || invalid === "description" || invalid === "role"}>
        <div className="grid gap-3.5 @min-[40rem]:grid-cols-2">
          <Field>
            <FieldLabel>Identifiant</FieldLabel>
            <p className="m-0 flex min-h-9 items-center gap-2 rounded-md border border-dashed bg-muted px-2.5 font-mono text-muted-foreground"><LockSimpleIcon aria-hidden className="size-3.5" />{persona}</p>
            <FieldDescription>L’identifiant ne change jamais : ses conversations, ses tâches, ses droits, ses workflows et ses topics Telegram le désignent par lui.</FieldDescription>
          </Field>
          <Field>
            <FieldLabel htmlFor="pz-given">Nom affiché</FieldLabel>
            <Input id="pz-given" value={draft.name} maxLength={MAX_NAME_CHARS} placeholder={persona} aria-invalid={invalid === "name" || undefined} onChange={(ev) => { const v = ev.currentTarget.value; edit((d) => ({ ...d, name: v })) }} />
            <FieldDescription>Le nom que vous lisez ici. Vide : celui de l’identifiant.</FieldDescription>
          </Field>
          <Field className="@min-[40rem]:col-span-2">
            <FieldLabel htmlFor="pz-desc">Description courte</FieldLabel>
            <Input id="pz-desc" value={draft.description} aria-invalid={invalid === "description" || undefined} onChange={(ev) => { const v = ev.currentTarget.value; edit((d) => ({ ...d, description: v })) }} />
            <FieldDescription>Une ligne : ce que fait {nameOf(persona)}{persona === DEFAULT_PERSONA ? "." : ", lue par le Coordinateur pour savoir à qui confier une tâche."}</FieldDescription>
          </Field>
        </div>
        <RoleField value={draft.role} invalid={invalid === "role"} onChange={(role) => edit((d) => ({ ...d, role }))} />
      </Section>

      <Section id="pz-h-model" title="Modèle" invalid={invalid === "model"}>
        <ModelField view={view} value={draft.model} models={models} invalid={invalid === "model"} onChange={(model) => edit((d) => ({ ...d, model }))} />
        {view.readers && (
          <>
            <div className="flex flex-wrap items-center gap-3">
              <Switch id={onlySwitch} checked={draft.onlyModel} onCheckedChange={(on) => edit((d) => ({ ...d, onlyModel: on === true }))} data-action="only-model-toggle" />
              <label htmlFor={onlySwitch} className="font-medium">N’utiliser que ce modèle</label>
            </div>
            <p className="m-0 text-meta text-muted-foreground">Tout ce qui lit ses conversations passe par son modèle, ou n’est pas fait.</p>
            {view.readers.coordinator_note && <p className="m-0 text-meta text-warn">{view.readers.coordinator_note}</p>}
            <ReadersList persona={persona} readers={view.readers} unsaved={draft.onlyModel !== base.onlyModel || draft.model !== base.model} />
          </>
        )}
      </Section>

      <Section id="pz-h-rights" focusable title="Droits (outils)" invalid={invalid === "tools" || invalid === "access" || invalid === "mcp"}
        aside={<RightsCount view={view} draft={draft} />}>
        <p className="m-0 text-meta text-muted-foreground">Une case cochée veut dire que <strong className="font-medium text-foreground">le persona peut utiliser l’outil</strong>. Un outil qui agit peut encore vous demander votre accord, par une carte dans la conversation. Les accords donnés avec « Toujours » se retirent dans <a className="text-info" href="#administration/droits">Administration › Droits</a>.</p>
        <div className="flex flex-wrap gap-x-4.5 gap-y-2 text-meta text-muted-foreground">
          <span className="inline-flex items-center gap-1.5"><StatePill state="all" />comprend les outils ajoutés plus tard</span>
          <span className="inline-flex items-center gap-1.5"><StatePill state="some" />seulement les outils cochés</span>
        </div>
        <Field className="max-w-sm">
          <FieldLabel htmlFor="pz-access">Accès</FieldLabel>
          <NativeSelect id="pz-access" className="w-full" value={draft.access} aria-invalid={invalid === "access" || undefined} onChange={(ev) => { const v = ev.currentTarget.value; edit((d) => ({ ...d, access: v })) }}>
            <NativeSelectOption value="full">Complet</NativeSelectOption>
            <NativeSelectOption value="read-only">Lecture seule</NativeSelectOption>
          </NativeSelect>
          <FieldDescription>Lecture seule retire au persona les outils de Bosco qui écrivent (fichiers, tâches…) et bash. Elle ne change rien à ce que fait un outil MCP coché : n’accordez que ceux dont vous acceptez l’effet.</FieldDescription>
        </Field>
        <div className="flex flex-col gap-2.5">
          {view.tools.map((g) => (
            <GroupCard key={g.id} judged={view.decision_model !== false && !draft.onlyModel} persona={persona} group={g} value={draft.groups[g.id] ?? { whole: false, granted: [] }}
              readOnly={draft.access === "read-only"} skill={!!draft.groups.agentic && (draft.groups.agentic.whole || draft.groups.agentic.granted.includes("skill"))}
              invalid={notice?.kind === "invalid" && notice.field === `/tools/${g.id}`}
              onChange={(gd) => edit((d) => ({ ...d, groups: { ...d.groups, [g.id]: gd } }))} />
          ))}
          <McpCard view={view} draft={draft} invalid={invalid === "mcp"} onChange={(mcp) => edit((d) => ({ ...d, mcp }))} />
          <AgentsCard view={view} onlyModel={draft.onlyModel} granted={draft.agents} invalid={invalid === "agents"} onChange={(agents) => edit((d) => ({ ...d, agents }))} />
          <WorkflowTools persona={persona} onUnauthorized={onUnauthorized} />
        </div>
      </Section>

      <Section id="pz-h-dir" title="Dossier de travail" invalid={invalid === "root"}>
        <RootField view={view} value={draft.root} invalid={invalid === "root"} onChange={(root) => edit((d) => ({ ...d, root }))} />
      </Section>

      <Section id="pz-h-mem" title="Mémoire" invalid={invalid === "memory"}>
        {view.memory === undefined
          ? <p className="m-0 text-muted-foreground">Cette version de Bosco ne connaît pas encore la mémoire des personas.</p>
          : <MemorySection persona={persona} enabled={draft.memory} onToggle={(memory) => edit((d) => ({ ...d, memory }))} onUnauthorized={onUnauthorized} />}
      </Section>

      <Section id="pz-h-auto" title="Tâches automatiques" invalid={invalid === "auto_tasks" || !!invalidLimit}>
        <div className="flex flex-wrap items-center gap-3">
          <Switch id={autoSwitch} checked={draft.autoTasks} onCheckedChange={(on) => edit((d) => ({ ...d, autoTasks: on === true }))} data-action="auto-tasks-toggle" />
          <label htmlFor={autoSwitch} className="font-medium">Tâches automatiques activées</label>
        </div>
        <p className="m-0 text-meta text-muted-foreground">{AUTO_TASKS_TEXT}</p>
        <div className="grid max-w-xl gap-3.5 @min-[40rem]:grid-cols-2">
          <Field>
            <FieldLabel htmlFor={autoConcurrentId}>Tâches simultanées</FieldLabel>
            <Input id={autoConcurrentId} data-limit="concurrent" type="number" min={1} max={100} step={1} inputMode="numeric"
              value={draft.autoConcurrent.text} placeholder={autoStatus ? `Défaut : ${autoStatus.per_persona}` : "Défaut global"}
              aria-invalid={!!concurrentRefusal || undefined} aria-describedby={concurrentRefusal ? autoConcurrentErrorId : undefined}
              onChange={(ev) => { const next = readLimitInput(ev.currentTarget); edit((d) => ({ ...d, autoConcurrent: next })) }} />
            <FieldDescription>Nombre de tâches automatiques de ce persona en cours en même temps (1 à 100). Vide : la limite globale.</FieldDescription>
            {concurrentRefusal && <FieldError id={autoConcurrentErrorId}>{concurrentRefusal}</FieldError>}
          </Field>
          <Field>
            <FieldLabel htmlFor={autoHourId}>Tâches par heure</FieldLabel>
            <Input id={autoHourId} data-limit="hourly" type="number" min={1} max={100} step={1} inputMode="numeric"
              value={draft.autoPerHour.text} placeholder={autoStatus ? `Défaut : ${autoStatus.per_hour}` : "Défaut global"}
              aria-invalid={!!hourlyRefusal || undefined} aria-describedby={hourlyRefusal ? autoHourErrorId : undefined}
              onChange={(ev) => { const next = readLimitInput(ev.currentTarget); edit((d) => ({ ...d, autoPerHour: next })) }} />
            <FieldDescription>Nombre de démarrages automatiques de ce persona dans l’heure UTC (1 à 100). Vide : la limite globale.</FieldDescription>
            {hourlyRefusal && <FieldError id={autoHourErrorId}>{hourlyRefusal}</FieldError>}
          </Field>
        </div>
        <p className="m-0 text-meta text-muted-foreground">Ces limites sont propres à ce persona ; la limite totale en cours reste commune à tous les personas.</p>
        {autoStatusLine && <p data-section="auto-tasks-status" className="m-0 text-meta text-accent-text">{autoStatusLine}</p>}
      </Section>

      <Section id="pz-h-conv" title="Conversations">
        {!conversations && <p className="m-0 text-muted-foreground">Lecture…</p>}
        {conversations?.length === 0 && <p className="m-0 text-muted-foreground">Aucune conversation avec {nameOf(persona)}.</p>}
        {conversations && conversations.length > 0 && (
          <ul aria-label={`Conversations avec ${nameOf(persona)}`} className="m-0 flex list-none flex-col gap-1 p-0">
            {conversations.slice(0, 5).map((c) => (
              <li key={c.id}><a href={`#conversation/${encodeURIComponent(persona)}/${encodeURIComponent(c.id)}`} className="text-info no-underline hover:underline">{c.title || "Conversation sans titre"}</a>
                <span className="text-meta text-muted-foreground"> · {c.live ? "active" : "arrêtée"}</span></li>
            ))}
          </ul>
        )}
        <p className="m-0 text-meta text-muted-foreground">Enregistrer ne touche à aucune conversation : leur historique reste, et celles en cours gardent la version avec laquelle elles ont commencé.</p>
      </Section>

      <PauseSection persona={persona} paused={paused} onPaused={onPaused} onUnauthorized={onUnauthorized} />
      <DeleteSection persona={persona} onDeleted={onDeleted} onUnauthorized={onUnauthorized} />
    </article>
  )
}

const capital = (s: string) => s.charAt(0).toUpperCase() + s.slice(1)

/** The first diagnostic's path of a refusal (`/tools/files`, `/model`…), or "" when it names none. */
function diagnosticPath(body: unknown): string {
  const errors = (body as { errors?: { path?: unknown }[] } | null)?.errors
  const path = Array.isArray(errors) ? errors[0]?.path : undefined
  return typeof path === "string" ? path : ""
}

const time = (d: Date) => d.toLocaleTimeString("fr-FR", { timeZone: ownerZone(), hour: "2-digit", minute: "2-digit" })
const basename = (p: string) => p.split("/").pop() ?? p

function NoticeView({ notice, file, onReread }: { notice: Notice | null; file: string; onReread: () => void }) {
  if (!notice) return null
  if (notice.kind === "saved") {
    const parts = [
      notice.now.length > 0 && `En vigueur : ${fieldsFr(notice.now)}.`,
      notice.next.length > 0 && `En vigueur dès le prochain message, dans les conversations en cours aussi : ${fieldsFr(notice.next)}.`,
      ...notice.refused.map((r) => `Non mis en service${r.server ? ` pour le serveur ${r.server}` : ""} : ${r.why}.${r.kept_former ? " L’ancienne connexion reste en service." : ""}`),
    ].filter(Boolean)
    return (
      <p role="status" className="m-0 flex items-start gap-2 rounded-lg bg-tint px-3 py-2 text-meta text-accent-text">
        <CheckCircleIcon aria-hidden className="mt-0.5 size-4 shrink-0" />
        <span>Enregistré à {time(notice.at)} dans {basename(file)}. {parts.length ? parts.join(" ") : "Aucun champ n’a changé."}</span>
      </p>
    )
  }
  return (
    <Alert variant="destructive">
      <WarningIcon aria-hidden />
      <AlertTitle>{notice.kind === "changed" ? "Le fichier a changé depuis sa lecture" : notice.kind === "invalid" ? "Modification refusée" : "Enregistrement impossible"}</AlertTitle>
      <AlertDescription className="[overflow-wrap:anywhere]">
        {notice.kind === "changed" && <>
          <p className="m-0">Un autre enregistrement ou une modification à la main l’a changé. Rien n’a été écrit, et vos modifications sont toujours là.</p>
          <Button variant="outline" size="sm" className="mt-2" onClick={onReread}><ArrowCounterClockwiseIcon aria-hidden />Relire le fichier (abandonne vos modifications)</Button>
        </>}
        {notice.kind === "invalid" && <p className="m-0">{notice.field ? <><code className="font-mono">{notice.field}</code> : </> : null}{notice.message}. Rien n’a été écrit.</p>}
        {notice.kind === "failed" && <p className="m-0">{notice.message}. Rien n’a été écrit ; vos modifications sont toujours là.</p>}
      </AlertDescription>
    </Alert>
  )
}

function Section({ id, title, aside, invalid, focusable, children }: { id: string; title: string; aside?: ReactNode; invalid?: boolean; focusable?: boolean; children: ReactNode }) {
  return (
    <section aria-labelledby={id} data-invalid={invalid || undefined} className="flex flex-col gap-3 border-t py-5.5">
      <div className="flex flex-wrap items-baseline gap-2.5">
        <h2 id={id} tabIndex={focusable ? -1 : undefined} className={cn("m-0 text-lead font-semibold", invalid && "text-destructive")}>{title}</h2>
        {aside && <span className="ml-auto text-meta text-muted-foreground">{aside}</span>}
      </div>
      {children}
    </section>
  )
}

function RoleField({ value, invalid, onChange }: { value: string; invalid: boolean; onChange: (role: string) => void }) {
  const [mode, setMode] = useState<"write" | "preview">("write")
  const lines = value.split("\n").length
  const hint = useId()
  return (
    <Field>
      <FieldLabel htmlFor="pz-role">Rôle</FieldLabel>
      <Tabs value={mode} onValueChange={(v) => setMode(v === "preview" ? "preview" : "write")} className="overflow-hidden rounded-lg border bg-card">
        <div className="flex flex-wrap items-center gap-2 border-b bg-muted/60 px-2 py-1.5">
          <TabsList aria-label="Mode de l’éditeur">
            <TabsTrigger value="write">Écrire</TabsTrigger>
            <TabsTrigger value="preview">Aperçu</TabsTrigger>
          </TabsList>
          <span className="text-meta text-muted-foreground">Markdown · titres, listes, **gras**</span>
          <span className="num ml-auto text-meta text-muted-foreground">{lines} ligne{lines > 1 ? "s" : ""} · {value.length} caractères</span>
        </div>
        <TabsContent value="write">
          <Textarea id="pz-role" value={value} spellCheck aria-describedby={hint} aria-invalid={invalid || undefined}
            onChange={(ev) => onChange(ev.currentTarget.value)}
            className="min-h-72 rounded-none border-0 px-3.5 py-3 leading-relaxed shadow-none focus-visible:ring-0" />
        </TabsContent>
        <TabsContent value="preview">
          <Markdown text={value} className="min-h-72 px-3.5 py-3 leading-relaxed [&_h1,&_h2,&_h3]:mt-3 [&_h1,&_h2,&_h3]:mb-1 [&_h1,&_h2,&_h3]:font-semibold [&_ol]:pl-5 [&_p]:my-0 [&_p]:mb-2 [&_ul]:list-disc [&_ul]:pl-5" />
        </TabsContent>
      </Tabs>
      <FieldDescription id={hint}>{ROLE_HINT} Écrivez-le à la deuxième personne (« Vous tenez le budget… »).</FieldDescription>
    </Field>
  )
}

/** The host's account of who reads what, as saved. */
function ReadersList({ persona, readers, unsaved }: { persona: string; readers: Readers; unsaved: boolean }) {
  return (
    <div className="flex flex-col gap-1.5" data-section="readers">
      <h3 className="m-0 font-medium">Qui lit ce que lit {nameOf(persona)}</h3>
      {unsaved && <p className="m-0 text-meta text-warn">Selon les réglages enregistrés : enregistrez pour voir la nouvelle liste.</p>}
      <ul className="m-0 flex list-none flex-col gap-2 p-0">
        {readers.lines.map((line) => (
          <li key={line.model}>
            <span className="font-mono [overflow-wrap:anywhere]">{line.model}</span>{line.provider && <span className="text-muted-foreground"> (chez {line.provider})</span>}
            <ul className="m-0 list-disc pl-5 text-meta text-muted-foreground">{line.jobs.map((job) => <li key={job}>{job}</li>)}</ul>
          </li>
        ))}
      </ul>
      {readers.not_run.length > 0 && (
        <>
          <p className="m-0 font-medium">Ce qui n’est plus fait</p>
          <ul className="m-0 list-disc pl-5 text-meta text-muted-foreground">{readers.not_run.map((what) => <li key={what}>{what}</li>)}</ul>
        </>
      )}
      <p className="m-0 text-meta text-muted-foreground">{readers.note}</p>
    </div>
  )
}

const SOURCE_FR: Record<string, string> = {
  host: "le modèle donné au démarrage de Bosco", assignment: "l’affectation de config.json", definition: "ce fichier",
  default_agent: "le modèle de l’agent par défaut de config.json", unassigned: "aucun réglage",
}

function ModelField({ view, value, models, invalid, onChange }: { view: DefinitionView; value: string | null; models: { name: string; gateway?: string; provider_group?: string }[] | null; invalid: boolean; onChange: (m: string | null) => void }) {
  const m = view.model
  const groups = useMemo(() => {
    const out = new Map<string, string[]>()
    for (const x of models ?? []) {
      const key = [x.gateway, x.provider_group].filter(Boolean).join(" · ") || "Modèles"
      out.set(key, [...(out.get(key) ?? []), x.name])
    }
    return [...out.entries()]
  }, [models])
  const known = (models ?? []).some((x) => x.name === value)
  return (
    <>
      <Field className="max-w-md">
        <FieldLabel htmlFor="pz-model">Modèle de ce persona</FieldLabel>
        <NativeSelect id="pz-model" className="w-full" value={value ?? ""} aria-invalid={invalid || undefined} disabled={!models}
          onChange={(ev) => { const v = ev.currentTarget.value; onChange(v === "" ? null : v) }}>
          <NativeSelectOption value="">Aucun : le modèle par défaut{m.default_agent ? ` (${m.default_agent})` : ""}</NativeSelectOption>
          {value && !known && <NativeSelectOption value={value}>{value} (absent du catalogue)</NativeSelectOption>}
          {groups.map(([g, names]) => (
            <NativeSelectOptGroup key={g} label={g}>{names.map((n) => <NativeSelectOption key={n} value={n}>{n}</NativeSelectOption>)}</NativeSelectOptGroup>
          ))}
        </NativeSelect>
        <FieldDescription>Le modèle de ses conversations. Chacune peut en choisir un autre, qu’elle garde.</FieldDescription>
      </Field>
      {m.host_override && (
        <Alert className="border-warn/45 bg-warn/8"><LockSimpleIcon aria-hidden className="text-warn" />
          <AlertTitle>Imposé au démarrage : <span className="font-mono">{m.host_override}</span></AlertTitle>
          <AlertDescription>Bosco a été lancé avec ce modèle pour tous les personas. Votre choix est enregistré et s’appliquera quand il sera lancé sans.</AlertDescription></Alert>
      )}
      {!m.host_override && m.assignment && (
        <Alert className="border-warn/45 bg-warn/8"><LockSimpleIcon aria-hidden className="text-warn" />
          <AlertTitle>Imposé par la configuration globale : <span className="font-mono">{m.assignment}</span></AlertTitle>
          <AlertDescription><span className="font-mono">agents.{view.persona}.model</span> dans config.json l’emporte sur ce choix, et ne se modifie pas ici. Votre choix est enregistré et prendra effet quand cette ligne sera retirée.</AlertDescription></Alert>
      )}
      <p className="m-0 text-meta text-muted-foreground">Aujourd’hui, une nouvelle conversation démarre avec {m.effective ? <code className="font-mono">{m.effective}</code> : "aucun modèle"}, choisi par {SOURCE_FR[m.source] ?? m.source}.</p>
    </>
  )
}

function StatePill({ state, label }: { state: GroupState; label?: string }) {
  return (
    <Badge variant={state === "all" ? "default" : "outline"} className={cn(state === "some" && "border-dashed border-warn text-warn", state === "none" && "text-muted-foreground")}>
      {label ?? (state === "all" ? "Groupe entier" : state === "some" ? "Sélection" : "Aucun")}
    </Badge>
  )
}

function RightsCount({ view, draft }: { view: DefinitionView; draft: Draft }) {
  const { native, mcp } = grantedCount(view, draft)
  return <>{native} outil{native > 1 ? "s" : ""} de Bosco · {mcp} outil{mcp > 1 ? "s" : ""} MCP</>
}

const GROUP_FR: Record<string, [string, string]> = {
  files: ["Fichiers", "Lire et écrire dans le dossier de travail"],
  agentic: ["Agentique", "Questions, compétences, sous-agents"],
  web: ["Web", "Lire une adresse http(s) avec fetch"],
  shell: ["Shell", "Commandes générales avec bash"],
  memory: ["Mémoire", "Noter un fait que vous lui demandez de retenir"],
  connections: ["Connexions", "Préparer la feuille qui connecte un service ou déclare un agent extérieur, que vous enregistrez"],
  settings: ["Réglages de Bosco", "Lire les réglages et préparer un changement que vous enregistrez"],
  displays: ["Réponses dessinées", "Dessiner une réponse et préparer la boîte pour la garder"],
  tasks: ["Tâches", "Le tableau des tâches du moteur"],
  reminders: ["Rappels", "Lire, poser et arrêter des rappels pour vous"],
  delegation: ["Délégation", "Confier un but au tour d’un autre persona"],
  missions: ["Missions", "Préparer vos missions programmées et les lire, sans rien programmer"],
  introspection: ["Introspection", "Lire qui peut faire quoi, avec quel modèle, et rédiger des brouillons de persona"],
  workflow_notes: ["Notes vers un workflow", "Lancer un workflow approuvé sur une de vos notes ; accordé à part, au Coordinateur seul"],
  workflows: ["Workflows", "Lire les workflows et exécutions, proposer un changement"],
  system: ["Système", "Les autres outils de Bosco"],
}

/** What a group with nothing grantable says, from the server's reasons rather than from the persona's name. */
function unavailableLabel(group: DefinitionGroup) {
  const reasons = group.tools.map((t) => t.reason ?? "")
  if (reasons.length > 0 && reasons.every((r) => /granted to the Coordinator only/.test(r))) return "Réservé au Coordinateur"
  return "Rien à accorder"
}

/** Why a tool cannot be granted, in French when the server's reason is one this page knows. */
function reasonFr(reason: string | undefined) {
  if (!reason) return "indisponible"
  if (/delegates to a persona, granted to the Coordinator only/.test(reason)) return "délègue à un persona, réservé au Coordinateur"
  if (/prepares the owner's missions, granted to the Coordinator only/.test(reason)) return "prépare vos missions, réservé au Coordinateur"
  if (/reads the host, granted to the Coordinator only/.test(reason)) return "lit la configuration de Bosco, réservé au Coordinateur"
  if (/granted to the Coordinator only/.test(reason)) return "outil du moteur, réservé au Coordinateur"
  if (/never granted to a persona/.test(reason)) return "jamais accordé à un persona"
  if (/^unknown tool/.test(reason)) return "outil inconnu de cette version"
  return reason
}

function GroupCard({ persona, group, value, invalid, onChange, readOnly, skill, judged }: { persona: string; group: DefinitionGroup; value: { whole: boolean; granted: string[] }; invalid: boolean; onChange: (v: { whole: boolean; granted: string[] }) => void; readOnly?: boolean; skill?: boolean; judged?: boolean }) {
  const [name, desc] = GROUP_FR[group.id] ?? [group.id, ""]
  const grantable = group.tools.filter((t) => t.available)
  const state = groupState(group, value)
  const total = grantable.length
  const count = value.whole ? total : value.granted.filter((n) => grantable.some((t) => t.name === n)).length
  const pill = !group.whole_allowed && total > 0
    ? (count === 0 ? "Aucun" : `Par outil · ${count} sur ${total}`)
    : state === "some" ? `Sélection · ${count} sur ${total}` : undefined
  const headId = useId()
  return (
    <div role="group" aria-labelledby={headId} data-state={state} className={cn("rounded-xl border bg-card", invalid && "border-destructive")}>
      <div className={cn("flex flex-wrap items-center gap-x-2.5 gap-y-1 px-3 py-2.5", state === "all" && group.whole_allowed && "rounded-t-xl bg-tint")}>
        <Checkbox aria-label={`${name} : ${group.whole_allowed ? (value.whole ? "retirer le groupe entier" : "accorder le groupe entier") : "cocher ou décocher ses outils"}`}
          checked={state === "all" ? true : state === "some" ? "indeterminate" : false}
          disabled={total === 0} onCheckedChange={() => onChange(toggleGroup(group, value))} />
        <span id={headId} className="font-semibold">{name}</span>
        <span className="text-meta text-muted-foreground">{desc}</span>
        {total > 0 ? <span className="ml-auto"><StatePill state={!group.whole_allowed && state === "all" ? "some" : state} label={pill} /></span>
          : <span className="ml-auto text-meta text-muted-foreground">{unavailableLabel(group)}</span>}
      </div>
      <ul aria-label={name} className="m-0 grid list-none gap-x-2 gap-y-0.5 border-t p-0 px-3 py-2 @min-[40rem]:grid-cols-3">
          {group.tools.map((t) => {
            const on = t.available && (value.whole || value.granted.includes(t.name))
            const id = `${headId}-${t.name}`
            return (
              <li key={t.name} className="flex min-h-8 min-w-0 items-center gap-2 @max-[40rem]:min-h-11" title={t.available ? undefined : reasonFr(t.reason)}>
                <Checkbox id={id} checked={on} disabled={!t.available} onCheckedChange={() => onChange(toggleTool(group, value, t.name))} />
                <label htmlFor={id} className={cn("min-w-0 truncate font-mono text-meta", !t.available && "text-muted-foreground line-through decoration-muted-foreground/50", value.whole && "text-muted-foreground")}>{t.name}</label>
                {!t.available && <span className="sr-only">, {reasonFr(t.reason)}</span>}
              </li>
            )
          })}
        </ul>
      {group.id === "shell" && total > 0 && <OutsideNote kind="shell" granted={value.granted.includes("bash")} readOnly={!!readOnly} skill={!!skill} judged={!!judged} />}
      {group.id === "web" && total > 0 && <OutsideNote kind="web" granted={value.granted.includes("fetch")} readOnly={!!readOnly} skill={!!skill} judged={!!judged} />}
      {group.id === "delegation" && total > 0 && (
        <p className="m-0 px-3 pb-2.5 text-meta text-muted-foreground" data-section="delegation-group-note">
          Avec <code className="font-mono">persona_delegate</code>, {nameOf(persona)} confie un but à un autre persona : un tour de celui-ci tourne tout de suite, dans une nouvelle conversation à lui, avec son modèle, sa mémoire et ses droits, mais sans vous. Il n’y a ni écriture du moteur ni question pour vous. Son shell et son fetch, s’il les a, tournent sans vous, chaque appel jugé par vos règles puis par le modèle « Décision » ; un appel qui demanderait votre accord lui est refusé avec la raison, et il essaie autrement ou se dit bloqué. Le travail est une tâche du tableau, et la réponse revient dans la conversation. Ce n’est pas l’outil <code className="font-mono">task</code> (un sous-agent), ni une simple attribution de tâche, qui ne démarre rien.
        </p>
      )}
      {group.id === "missions" && total > 0 && (
        <p className="m-0 px-3 pb-2.5 text-meta text-muted-foreground" data-section="missions-group-note">
          Chaque outil s’accorde à part. Avec <code className="font-mono">mission_draft</code>, {nameOf(persona)} prépare une mission (un persona, un but, quand) que vous relisez dans sa conversation : un brouillon ne programme jamais rien par lui-même, seul votre clic sur « Programmer la mission » le fait. Avec <code className="font-mono">missions_read</code>, il lit la liste de vos missions, sans pouvoir les arrêter ni les changer.
        </p>
      )}
      {group.id === "tasks" && total > 0 && <p className="m-0 px-3 pb-2.5 text-meta text-muted-foreground">Une tâche que {nameOf(persona)} crée porte son nom comme auteur. <code className="font-mono">task_create</code> ne lui est offert que dans vos conversations, et seulement avec l’accès Complet.</p>}
      {group.id === "introspection" && (
        <p className="m-0 px-3 pb-2.5 text-meta text-muted-foreground">
          {total > 0
            ? "N’enregistre rien : lit la description, l’accès, les droits en vigueur et le modèle de chaque persona, les modèles du catalogue, et pour chaque serveur MCP ce qui est accordé à côté de ce que le service peut vraiment appeler (un outil accordé peut être injoignable). Avec persona_draft, rédige un brouillon de création ou de modification de persona, que vous relisez dans sa conversation et que vous seul enregistrez. Ni chemin, ni adresse, ni autre conversation ; aucun outil MCP n’est appelé."
            : "Réservé au Coordinateur : ces lectures de la configuration de Bosco ne s’accordent qu’à lui."}
        </p>
      )}
      {group.id === "memory" && total > 0 && (
        <p className="m-0 px-3 pb-2.5 text-meta text-muted-foreground" data-section="memory-group-note">
          Avec <code className="font-mono">memory_remember</code>, {nameOf(persona)} note un fait que vous lui demandez de retenir dans une de vos conversations. Il faut aussi activer sa mémoire (section Mémoire) : sans elle, rien n’est noté. Le fait apparaît dans la section Mémoire comme noté par {nameOf(persona)}, avec ses mots, et vous pouvez le supprimer. Seules les conversations nouvelles ou reprises le lisent.
        </p>
      )}
      {group.id === "reminders" && total > 0 && <p className="m-0 px-3 pb-2.5 text-meta text-muted-foreground">Un rappel posé par {nameOf(persona)} vous prévient dans Aujourd’hui et dans sa conversation ; il ne réveille pas {nameOf(persona)} et ne lance rien. Il ne pose ou n’arrête un rappel que dans vos conversations, avec l’accès Complet, et seulement les siens ; quand une carte vous le demande, elle ne propose jamais « Toujours ».</p>}
      {state === "some" && group.whole_allowed && <p className="m-0 px-3 pb-2.5 text-meta text-muted-foreground">Sélection : un outil ajouté plus tard à {name} ne sera pas accordé tant que vous ne le cochez pas. Cocher tous ses outils accorde le groupe entier.</p>}
      {value.whole && <p className="m-0 px-3 pb-2.5 text-meta text-muted-foreground">Groupe entier : un outil ajouté plus tard à {name} sera accordé aussi. Décocher un outil passe le groupe en sélection.</p>}
      {group.tools.some((t) => !t.available) && total > 0 && <p className="m-0 px-3 pb-2.5 text-meta text-muted-foreground">Les outils barrés ne s’accordent pas : {[...new Set(group.tools.filter((t) => !t.available).map((t) => reasonFr(t.reason)))].join(" ; ")}.</p>}
    </div>
  )
}

/**
 * What granting bash or fetch means, and what the current draft makes of it. Both are granted by name only, to no
 * persona by default, and run only in the owner's own conversations through WithNav's permission flow.
 */
function OutsideNote({ kind, granted, readOnly, skill, judged }: { kind: "shell" | "web"; granted: boolean; readOnly: boolean; skill: boolean; judged: boolean }) {
  const flow = "Dans vos conversations, par le circuit d’autorisation habituel de WithNav : l’appel peut passer, être refusé ou vous être demandé ; une carte ne propose alors que « Une fois » ou « Refuser », jamais « Toujours »."
  const alone = "Il tourne aussi sans vous, dans les travaux confiés et les tâches : chaque appel est jugé par vos règles puis par le modèle « Décision » ; sans ce modèle, seules vos règles en laissent passer un."
  return (
    <div data-section={`${kind}-note`} className="flex flex-col gap-1 px-3 pb-2.5 text-meta text-muted-foreground">
      {granted && !judged && <p className="m-0 text-warn" data-status="no-judge">Aucun modèle « Décision » ne juge ses appels sans vous (aucun réglé, ou « N’utiliser que ce modèle » coché) : seules vos règles en laissent passer un. <a className="underline" href="#administration/roles">Régler le modèle « Décision »</a></p>}
      {kind === "shell" ? <>
        <p className="m-0"><code className="font-mono">bash</code> exécute des commandes générales avec votre compte utilisateur. Il démarre dans le dossier du persona sans y être enfermé, et ce n’est pas un bac à sable ; Python passe par lui (<code className="font-mono">python3</code>). Les identifiants de Bosco ne lui sont pas transmis.</p>
        <p className="m-0">{flow}</p>
        <p className="m-0">{alone}</p>
        <p className="m-0">La compétence python est fournie avec bash ; pour qu’il la charge, cochez aussi <code className="font-mono">skill</code> dans Agentique.</p>
        {granted && readOnly && <p className="m-0 font-medium text-warn" data-status="inactive">Inactif : en lecture seule, bash est retiré au persona.</p>}
        {granted && !readOnly && !skill && <p className="m-0 text-warn" data-status="no-skill">skill n’est pas coché : bash marche, mais la compétence python ne sera pas chargée.</p>}
      </> : <>
        <p className="m-0"><code className="font-mono">fetch</code> lit une adresse http(s), réseau local compris. La recherche web est un outil de serveur MCP, accordé serveur par serveur plus bas.</p>
        <p className="m-0">{flow}</p>
        <p className="m-0">{alone}</p>
      </>}
    </div>
  )
}

/** The declared outside agents the Coordinator may entrust work to, ticked one by one. */
function AgentsCard({ view, granted, invalid, onlyModel, onChange }: { view: DefinitionView; onlyModel: boolean; granted: string[]; invalid: boolean; onChange: (agents: string[]) => void }) {
  const declared = view.declared_agents ?? []
  // A granted agent since removed stays shown, so that it can be unticked.
  const rows = [...declared, ...granted.filter((id) => !declared.some((a) => a.id === id)).map((id) => ({ id, name: id, enabled: false, gone: true }))]
  const headId = useId()
  if (view.persona !== "coordinator") return null
  return (
    <div role="group" aria-labelledby={headId} data-section="agents-rights" className={cn("rounded-xl border bg-card", invalid && "border-destructive")}>
      <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1 px-3 py-2.5">
        <span id={headId} className="font-semibold">Agents extérieurs</span>
        <span className="text-meta text-muted-foreground">Leur confier un travail avec <code className="font-mono">agent_delegate</code></span>
      </div>
      <div className="flex flex-col gap-1.5 border-t px-3 py-2.5">
        {rows.length === 0 && <p className="m-0 text-meta text-muted-foreground">Aucun agent déclaré. <a className="underline" href="#administration/acp">Déclarer un agent</a></p>}
        {rows.map((a) => (
          <label key={a.id} className="flex min-h-8 min-w-0 items-center gap-2 @max-[40rem]:min-h-11">
            <Checkbox data-agent={a.id} aria-label={`Agent ${a.name}`} checked={granted.includes(a.id)}
              onCheckedChange={() => onChange(granted.includes(a.id) ? granted.filter((g) => g !== a.id) : [...granted, a.id])} />
            <span className="min-w-0 [overflow-wrap:anywhere]">{a.name} <span className="font-mono text-meta text-muted-foreground">{a.id}</span></span>
            {!a.enabled && <span className="text-meta text-warn">{"gone" in a ? "plus déclaré" : "désactivé"}</span>}
          </label>
        ))}
        {onlyModel && granted.length > 0 && <p className="m-0 text-meta text-warn" data-status="only-model">« N’utiliser que ce modèle » est coché : rien ne sera confié à un agent, qui appelle son propre modèle.</p>}
        <p className="m-0 text-meta text-muted-foreground">Le travail est une tâche du tableau, qui tourne en arrière-plan 30 minutes au plus, un à la fois par agent. L’agent reçoit le but et vos mots de ce message, suit ses propres règles et appelle son propre modèle. Retirer un agent ne coupe pas un travail en cours.</p>
      </div>
    </div>
  )
}

function McpCard({ view, draft, invalid, onChange }: { view: DefinitionView; draft: Draft; invalid: boolean; onChange: (mcp: Record<string, ServerDraft>) => void }) {
  const servers = view.mcp.servers
  return (
    <div role="group" aria-label="MCP" className={cn("rounded-xl border bg-card", invalid && "border-destructive")}>
      <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1 px-3 py-2.5">
        <PlugsConnectedIcon aria-hidden className="size-4 text-muted-foreground" />
        <span className="font-semibold">MCP</span>
        <span className="text-meta text-muted-foreground">Outils des serveurs MCP, dont la recherche web</span>
      </div>
      <div className="flex flex-col gap-2.5 border-t px-3 py-2.5">
        {view.mcp.error && <p className="m-0 text-meta text-destructive">Les déclarations de persona-mcp.json n’ont pas pu être lues : {view.mcp.error}</p>}
        {servers.length === 0 && <p className="m-0 text-meta text-muted-foreground">Aucun serveur MCP déclaré ni accordé.</p>}
        {servers.map((s) => (
          <ServerCard key={s.id} server={s} value={draft.mcp[s.id] ?? { whole: false, tools: [] }}
            invalid={invalid} onChange={(sd) => onChange({ ...draft.mcp, [s.id]: sd })} />
        ))}
        <p className="m-0 text-meta text-muted-foreground">Un serveur déclaré n’est accordé à personne tant que vous ne le cochez pas. Un outil ou un serveur ajouté sert dès le prochain message ; un outil retiré est refusé dès sa prochaine utilisation.</p>
      </div>
    </div>
  )
}

const MCP_STATE_FR: Record<string, string> = { ready: "prêt", starting: "démarrage", failed: "en échec", disabled: "désactivé", not_declared: "non déclaré" }

function ServerCard({ server, value, invalid, onChange }: { server: DefinitionServer; value: ServerDraft; invalid: boolean; onChange: (sd: ServerDraft) => void }) {
  const state = serverState(value)
  const offline = server.offered === null
  const tools = serverTools(server, value)
  const whole = wholeAllowed(server)
  const offered = server.offered ?? []
  const count = value.tools.length
  const pill = state === "all" ? "Serveur entier"
    : state === "some" ? (offline ? `Sélection · ${count} outil${count > 1 ? "s" : ""}` : `Sélection · ${value.tools.filter((t) => offered.includes(t)).length} sur ${offered.length}`)
      : "Aucun"
  const headId = useId()
  const status = !server.declared ? "non déclaré" : offline ? "injoignable" : server.state ? MCP_STATE_FR[server.state] ?? server.state : "déclaré"
  const canToggle = state !== "none" || whole || server.granted.length > 0
  return (
    <div role="group" aria-labelledby={headId} data-state={state} className="rounded-lg border">
      <div className={cn("flex flex-wrap items-center gap-x-2.5 gap-y-1 rounded-t-lg px-2.5 py-2", state === "all" && "bg-tint")}>
        <Checkbox data-mcp-server={server.id} aria-label={`Serveur ${server.id}`}
          checked={state === "all" ? true : state === "some" ? "indeterminate" : false}
          disabled={!canToggle} onCheckedChange={() => onChange(toggleServer(server, value))} />
        <span id={headId} className="font-mono font-medium">{server.id}</span>
        <span className={cn("text-meta", offline || !server.declared ? "text-warn" : "text-muted-foreground")}>{status}</span>
        <span className="ml-auto"><StatePill state={state} label={pill} /></span>
      </div>
      {!server.declared && <p className="m-0 flex items-start gap-1.5 px-2.5 pb-2 text-meta text-warn"><WarningIcon aria-hidden className="mt-0.5 size-3.5 shrink-0" /><span>Absent de persona-mcp.json : vous devez le déclarer dans <a className="underline" href="#administration/serveurs-mcp">Serveurs MCP</a> avant de pouvoir utiliser ses outils ou accorder le serveur entier.</span></p>}
      {offline && server.declared && <p className="m-0 flex items-start gap-1.5 px-2.5 pb-2 text-meta text-warn"><WarningIcon aria-hidden className="mt-0.5 size-3.5 shrink-0" />La liste de ses outils n’a pas pu être lue. Ce qui est accordé est gardé tel quel ; rien d’autre ne peut être coché avant qu’il réponde.</p>}
      {value.whole && offline && <p className="m-0 border-t px-2.5 py-2 text-meta text-muted-foreground">Accordé entier : tous ses outils, y compris ceux qu’il ajoutera.</p>}
      {!(value.whole && offline) && (tools.length === 0 ? <p className="m-0 border-t px-2.5 py-2 text-meta text-muted-foreground">{offline ? "Aucun outil accordé sur ce serveur." : "Ce serveur ne propose aucun outil."}</p> : (
        <ul aria-label={`Serveur MCP ${server.id}`} className="m-0 grid list-none gap-x-2 gap-y-0.5 border-t p-0 px-2.5 py-2 @min-[40rem]:grid-cols-2">
          {tools.map((t) => {
            const id = `${headId}-${t}`
            const gone = !offline && !offered.includes(t)
            const enabled = serverToolEnabled(server, value, t)
            return (
              <li key={t} className="flex min-h-8 min-w-0 items-center gap-2 @max-[40rem]:min-h-11" title={gone ? "Le serveur ne propose plus cet outil ; le nom accordé est gardé." : undefined}>
                <Checkbox id={id} checked={value.whole || value.tools.includes(t)} disabled={!enabled} onCheckedChange={() => onChange(toggleServerTool(server, value, t))} />
                <label htmlFor={id} className={cn("min-w-0 truncate font-mono text-meta", value.whole && "text-muted-foreground", gone && "text-warn")}>{t}</label>
                {gone && <span className="text-meta text-warn">plus proposé</span>}
              </li>
            )
          })}
        </ul>
      ))}
      {state === "some" && whole && !offline && <p className="m-0 px-2.5 pb-2 text-meta text-muted-foreground">Sélection : un outil que {server.id} ajoutera plus tard ne sera pas accordé. Cocher tous ses outils accorde le serveur entier.</p>}
      {state === "all" && !offline && <p className="m-0 px-2.5 pb-2 text-meta text-muted-foreground">Serveur entier : un outil qu’il ajoutera plus tard sera accordé aussi. Décocher un outil passe le serveur en sélection.</p>}
      {invalid && <span className="sr-only">Vérifiez ce serveur : l’enregistrement a été refusé.</span>}
    </div>
  )
}

function RootField({ view, value, invalid, onChange }: { view: DefinitionView; value: string | null; invalid: boolean; onChange: (root: string | null) => void }) {
  const configured = view.root.configured ?? view.root.default
  return (
    <Field>
      <FieldLabel htmlFor="pz-root">Chemin</FieldLabel>
      <div className="flex flex-wrap gap-2">
        <Input id="pz-root" className="min-w-0 flex-[1_1_16rem] font-mono" value={value ?? ""} placeholder={view.root.default} aria-invalid={invalid || undefined}
          onChange={(ev) => { const v = ev.currentTarget.value; onChange(v.trim() === "" ? null : v) }} />
        <Button variant="ghost" disabled={value === null} onClick={() => onChange(null)}>Revenir au défaut</Button>
      </div>
      <FieldDescription>
        Le seul dossier où le persona lit et écrit ses fichiers. Par défaut <code className="font-mono">{view.root.default}</code>. Le changer ne déplace aucun fichier ; ses conversations travaillent dans le nouveau dossier dès leur prochain message.
      </FieldDescription>
      {view.root.running !== configured && <p className="m-0 text-meta text-muted-foreground">En service : <code className="font-mono">{view.root.running}</code>.</p>}
    </Field>
  )
}
