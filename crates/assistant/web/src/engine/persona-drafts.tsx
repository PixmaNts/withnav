import { useCallback, useEffect, useState, useSyncExternalStore } from "react"
import { ArrowRightIcon, CheckIcon, UserPlusIcon, UserGearIcon, XIcon } from "@phosphor-icons/react"
import { HttpError, type SessionView } from "@withnav/chat"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Sheet, SheetClose, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet"
import { Markdown } from "../lib/markdown"
import { getDefinition, putDefinition, type DefinitionEdit, type DefinitionView } from "./conversation-client"
import { nameOf } from "./persona-names"

/**
 * The persona drafts the Coordinator wrote in a conversation with its `persona_draft` tool
 * (crates/assistant/src/introspection.rs): only a successful call's result is read, never what the model says about
 * it. A draft writes nothing; the owner reviews it here and either dismisses it (no write) or saves it with the
 * owner's own definition save, to a path built here from the persona's id, never the one the result names.
 */
export type PersonaDraft = {
  /** The tool call that produced it, the draft's identity in this conversation. */
  call: string
  kind: "edit" | "create"
  persona: string
  baseRevision: string
  changes: Record<string, unknown>
  applies: string
  body: DefinitionEdit
}

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)

/** The drafts of a conversation's successful `persona_draft` calls, oldest first. */
export function draftsIn(view: SessionView): PersonaDraft[] {
  const out: PersonaDraft[] = []
  for (const call of Object.values(view.tools)) {
    if (call.name !== "persona_draft" || call.status !== "ok" || !call.output) continue
    let parsed: unknown
    try { parsed = JSON.parse(call.output) } catch { continue }
    if (!isObject(parsed) || parsed.saved !== false || !isObject(parsed.draft)) continue
    const d = parsed.draft
    const save = isObject(d.save) ? d.save : null
    const body = save && isObject(save.body) ? save.body : null
    if ((d.kind !== "edit" && d.kind !== "create") || typeof d.persona !== "string" || !d.persona || typeof d.base_revision !== "string") continue
    // Only a save of the whole definition, on the revision the draft was made on.
    if (!save || save.method !== "PUT" || !body || body.revision !== d.base_revision || typeof body.role !== "string" || !Array.isArray(body.tools)) continue
    out.push({
      call: call.id, kind: d.kind, persona: d.persona, baseRevision: d.base_revision,
      changes: isObject(d.changes) ? d.changes : {}, applies: typeof d.applies === "string" ? d.applies : "", body: body as unknown as DefinitionEdit,
    })
  }
  return out
}

/** What became of a draft in this browser: saved, created, dismissed, or sent with no readable answer. */
export type DraftOutcome = "saved" | "created" | "dismissed" | "unknown"

// Kept per conversation and tool call, so a draft already saved or dismissed is never offered again, here or after a
// reload. Only ids and outcomes are stored, never a definition.
const KEY = "assistant.persona-drafts"
const listeners = new Set<() => void>()
let cache: Record<string, DraftOutcome> | null = null
function outcomes(): Record<string, DraftOutcome> {
  if (cache) return cache
  try { cache = JSON.parse(localStorage.getItem(KEY) ?? "{}") as Record<string, DraftOutcome> } catch { cache = {} }
  return cache!
}
const draftKey = (conversation: string, call: string) => `${conversation}:${call}`
export function record(conversation: string, call: string, outcome: DraftOutcome) {
  cache = { ...outcomes(), [draftKey(conversation, call)]: outcome }
  try { localStorage.setItem(KEY, JSON.stringify(cache)) } catch { /* private mode: kept for this page only */ }
  listeners.forEach((l) => l())
}
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }
export const useDraftOutcomes = () => useSyncExternalStore(subscribe, outcomes, outcomes)
export const outcomeOf = (all: Record<string, DraftOutcome>, conversation: string, call: string) => all[draftKey(conversation, call)]

/** Tells an open Personas editor that a persona's file changed, so it reads it again unless the owner has a draft. */
export const DEFINITION_SAVED = "assistant:definition-saved"

const APPLIES_FR: Record<string, string> = {
  "at once": "en vigueur aussitôt",
  "from the next message": "en vigueur dès le prochain message, dans les conversations en cours aussi",
}
const ACCESS_FR: Record<string, string> = { full: "complet", "read-only": "lecture seule" }
const names = (v: unknown) => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [])

/** Each requested change in words, exactly as the draft names it. */
export function changeLines(d: PersonaDraft): { label: string; value: string; long?: boolean }[] {
  const out: { label: string; value: string; long?: boolean }[] = []
  const c = d.changes
  if (typeof c.description === "string") out.push({ label: "Description", value: c.description })
  if (c.role !== undefined) out.push({ label: "Rôle", value: d.kind === "create" ? "écrit en entier (voir la définition complète)" : "remplacé en entier (texte ci-dessous)" })
  if (isObject(c.role_replace)) out.push({ label: "Rôle, passage remplacé", value: `« ${String(c.role_replace.old)} » → « ${String(c.role_replace.new)} »`, long: true })
  if ("model" in c) out.push({ label: "Modèle", value: c.model === null ? "le modèle par défaut" : String(c.model) })
  if (typeof c.only_model === "boolean") out.push({ label: "N’utiliser que ce modèle", value: c.only_model ? "activé" : "désactivé : d’autres modèles liront ce qu’il lit" })
  if (typeof c.access === "string") out.push({ label: "Accès", value: ACCESS_FR[c.access] ?? c.access })
  if (names(c.add_tools).length) out.push({ label: "Outils ajoutés", value: names(c.add_tools).join(", ") })
  if (names(c.remove_tools).length) out.push({ label: "Outils retirés", value: names(c.remove_tools).join(", ") })
  if (names(c.add_agents).length) out.push({ label: "Agents extérieurs ajoutés", value: names(c.add_agents).join(", ") })
  if (names(c.remove_agents).length) out.push({ label: "Agents extérieurs retirés", value: names(c.remove_agents).join(", ") })
  if (Array.isArray(c.mcp)) for (const s of c.mcp.filter(isObject)) {
    const tools = names(s.tools)
    out.push({ label: `MCP ${String(s.server)}`, value: s.whole === true ? "serveur entier" : tools.length ? tools.join(", ") : "retiré" })
  }
  return out
}

type Check = { status: "checking" } | { status: "open" } | { status: "stale"; text: string } | { status: "error"; text: string }
type Notice = { text: string; bad: boolean; link?: string }

/**
 * One draft, reviewable before anything is written: what it creates or changes, when that applies, and Enregistrer
 * (the owner's approval, one PUT of the definition) or Écarter (nothing written). Opening it reads the persona's
 * definition once, to say plainly when the draft is outdated or the persona already exists.
 */
export function DraftSheet({ draft, conversation, onClose, onUnauthorized }: { draft: PersonaDraft; conversation: string; onClose: () => void; onUnauthorized: () => void }) {
  const all = useDraftOutcomes()
  const outcome = outcomeOf(all, conversation, draft.call)
  const [check, setCheck] = useState<Check>({ status: "checking" })
  const [notice, setNotice] = useState<Notice | null>(null)
  const [busy, setBusy] = useState(false)
  const recheck = useCallback(async () => {
    setCheck({ status: "checking" })
    try {
      const view: DefinitionView = await getDefinition(draft.persona, onUnauthorized)
      if (draft.kind === "create") setCheck({ status: "stale", text: `Un persona « ${draft.persona} » existe déjà : ce brouillon de création ne peut plus être enregistré.` })
      else setCheck(view.revision === draft.baseRevision ? { status: "open" }
        : { status: "stale", text: "Le fichier de ce persona a changé depuis ce brouillon (déjà enregistré, ou modifié ailleurs) : il ne peut plus être enregistré tel quel. Demandez un nouveau brouillon au Coordinateur, ou modifiez-le dans Personas." })
    } catch (e) {
      if (e instanceof HttpError && e.status === 404) setCheck(draft.kind === "create" ? { status: "open" } : { status: "stale", text: `Le persona « ${draft.persona} » n’est plus servi : ce brouillon ne peut pas être enregistré.` })
      else setCheck({ status: "error", text: `Personas illisible (${e instanceof Error ? e.message : String(e)}) : l’état de ce brouillon n’est pas connu.` })
    }
  }, [draft, onUnauthorized])
  useEffect(() => { void recheck() }, [recheck])
  const save = async () => {
    setBusy(true)
    setNotice(null)
    try {
      // The persona's own definition route, built here; the body is the draft's, on its base revision.
      const saved = await putDefinition(draft.persona, draft.body, onUnauthorized) as DefinitionView & { created?: boolean }
      if (draft.kind === "create" || saved?.created) {
        record(conversation, draft.call, "created")
        setNotice({ text: `« ${draft.persona} » est créé.`, bad: false })
      } else {
        record(conversation, draft.call, "saved")
        window.dispatchEvent(new CustomEvent(DEFINITION_SAVED, { detail: draft.persona }))
        setNotice({ text: `Enregistré pour ${nameOf(draft.persona)} : ${APPLIES_FR[draft.applies] ?? draft.applies}.`, bad: false, link: `#personas/${encodeURIComponent(draft.persona)}` })
      }
    } catch (e) {
      if (e instanceof HttpError && e.reason === "definition_changed") setNotice({ text: "Refusé : le fichier a changé depuis ce brouillon. Rien n’a été écrit.", bad: true })
      else if (e instanceof HttpError && e.reason === "definition_exists") setNotice({ text: `Refusé : un persona « ${draft.persona} » existe déjà. Rien n’a été écrit.`, bad: true })
      else if (e instanceof HttpError && e.reason === "definition_invalid") setNotice({ text: `Refusé : ${e.message}. Rien n’a été écrit ; demandez un brouillon corrigé.`, bad: true })
      else if (e instanceof HttpError && e.status === 401) return
      else if (e instanceof HttpError && (e.status === 0 || e.status >= 500)) {
        // The save may have happened: never send it again from here.
        record(conversation, draft.call, "unknown")
        setNotice({ text: "Résultat inconnu : l’enregistrement a peut-être eu lieu. Il n’est pas renvoyé ; vérifiez dans Personas.", bad: true, link: `#personas/${encodeURIComponent(draft.persona)}` })
      } else setNotice({ text: `Non enregistré : ${e instanceof Error ? e.message : String(e)}.`, bad: true })
      void recheck()
    } finally { setBusy(false) }
  }
  const dismiss = () => { record(conversation, draft.call, "dismissed"); onClose() }
  const lines = changeLines(draft)
  const closed = outcome === "saved" || outcome === "created" || outcome === "dismissed" || outcome === "unknown"
  const b = draft.body
  return (
    <Sheet open onOpenChange={(open) => { if (!open) onClose() }}>
      <SheetContent side="right" showCloseButton={false} data-section="draft-sheet" className="w-[min(32rem,100vw)] gap-0 overflow-auto bg-background p-0 sm:max-w-[32rem]">
        <SheetHeader className="flex-row items-center justify-between border-b py-1 pr-1.5 pl-4">
          <SheetTitle className="font-semibold">Brouillon de persona</SheetTitle>
          <SheetClose render={<Button variant="ghost" size="icon" aria-label="Fermer" data-action="draft-close" />}><XIcon aria-hidden /></SheetClose>
        </SheetHeader>
        <article aria-label={`Brouillon : ${draft.persona}`} data-draft-call={draft.call} className="flex flex-col gap-3 p-4">
          <div className="flex flex-wrap items-center gap-2">
            <Badge variant="outline">{draft.kind === "create" ? "Nouveau persona" : "Modification"}</Badge>
            <span className="font-mono font-semibold [overflow-wrap:anywhere]">{draft.persona}</span>
          </div>
          <p className="m-0 text-meta text-muted-foreground">Rédigé par le Coordinateur. Rien n’est enregistré tant que vous ne l’enregistrez pas vous-même ; un message dans la conversation ne vaut pas accord.</p>
          {lines.length > 0 && (
            <dl aria-label="Changements demandés" className="m-0 grid grid-cols-[minmax(7rem,auto)_minmax(0,1fr)] gap-x-3 gap-y-1.5 rounded-xl border bg-card p-3.5">
              {lines.map((l) => <div key={l.label} className="contents"><dt className="text-muted-foreground">{l.label}</dt><dd className="m-0 [overflow-wrap:anywhere]">{l.value}</dd></div>)}
            </dl>
          )}
          {(draft.kind === "create" || draft.changes.role !== undefined) && (
            <details className="rounded-xl border bg-card px-3.5 py-2.5" open={draft.kind === "create"}>
              <summary className="cursor-pointer font-medium">{draft.kind === "create" ? "Définition complète" : "Nouveau rôle"}</summary>
              <div className="mt-2 flex flex-col gap-2 text-meta">
                {draft.kind === "create" && <p className="m-0"><span className="text-muted-foreground">Description : </span>{b.description}</p>}
                <Markdown text={b.role} className="rounded-md bg-muted/50 p-2.5 [&_p]:my-1 [&_ul]:list-disc [&_ul]:pl-5" />
                {draft.kind === "create" && <>
                  <p className="m-0"><span className="text-muted-foreground">Modèle : </span>{b.model ?? "le modèle par défaut"} · <span className="text-muted-foreground">accès : </span>{ACCESS_FR[b.access] ?? b.access}</p>
                  <p className="m-0"><span className="text-muted-foreground">Outils : </span>{b.tools.flatMap((g) => (g.whole ? [`${g.group} (groupe entier)`] : g.granted)).join(", ") || "aucun"}</p>
                  <p className="m-0"><span className="text-muted-foreground">MCP : </span>{b.mcp.length ? b.mcp.map((s) => `${s.server} (${s.whole ? "serveur entier" : s.tools.join(", ")})`).join(" ; ") : "aucun"}</p>
                </>}
              </div>
            </details>
          )}
          <p className="m-0 text-meta"><span className="text-muted-foreground">S’applique : </span>{APPLIES_FR[draft.applies] ?? draft.applies}</p>
          {check.status === "stale" && <p role="alert" className="m-0 text-meta text-warn">{check.text}</p>}
          {check.status === "error" && <p role="alert" className="m-0 text-meta text-destructive">{check.text}</p>}
          {notice && (
            <p role="status" className={notice.bad ? "m-0 text-destructive" : "m-0 text-accent-text"}>
              {notice.text}
              {notice.link && <> <a href={notice.link} data-action="draft-open-persona" className="inline-flex items-center gap-1 text-info no-underline hover:underline">Ouvrir dans Personas<ArrowRightIcon aria-hidden className="size-3.5" /></a></>}
            </p>
          )}
          {!notice && closed && <p role="status" className="m-0 text-muted-foreground">{outcome === "dismissed" ? "Écarté : rien n’a été écrit." : outcome === "unknown" ? "Envoyé sans réponse lisible : il n’est pas renvoyé. Vérifiez dans Personas." : outcome === "created" ? "Déjà créé depuis cette page." : "Déjà enregistré depuis cette page."}</p>}
          {!closed && (
            <div className="flex flex-wrap gap-2">
              <Button data-action="draft-save" disabled={busy || check.status !== "open"} onClick={() => void save()}><CheckIcon aria-hidden />{busy ? "Enregistrement…" : draft.kind === "create" ? "Créer ce persona" : "Enregistrer"}</Button>
              <Button variant="outline" data-action="draft-dismiss" disabled={busy} onClick={dismiss}>Écarter</Button>
            </div>
          )}
        </article>
      </SheetContent>
    </Sheet>
  )
}

/** A draft in the conversation's context, opening its sheet; done ones say what became of them. */
export function DraftItem({ draft, outcome, onOpen }: { draft: PersonaDraft; outcome: DraftOutcome | undefined; onOpen: () => void }) {
  const Icon = draft.kind === "create" ? UserPlusIcon : UserGearIcon
  const state = outcome === "saved" ? "enregistré" : outcome === "created" ? "créé" : outcome === "dismissed" ? "écarté" : outcome === "unknown" ? "résultat inconnu" : "à relire"
  return (
    <button type="button" data-action="draft-open" data-draft-call={draft.call} onClick={onOpen}
      className="flex w-full items-start gap-2 rounded-lg border bg-card p-2.5 text-left text-foreground hover:border-foreground/30">
      <Icon aria-hidden className="mt-0.5 size-4 shrink-0 text-warn" />
      <div className="min-w-0">
        <div className="font-medium [overflow-wrap:anywhere]">{draft.kind === "create" ? "Nouveau persona" : "Modifier"} {draft.persona}</div>
        <div className="text-muted-foreground">Brouillon de persona · {state}</div>
      </div>
    </button>
  )
}
