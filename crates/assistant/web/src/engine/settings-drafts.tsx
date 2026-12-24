import { useCallback, useEffect, useState, useSyncExternalStore } from "react"
import { CheckIcon, SlidersHorizontalIcon, XIcon } from "@phosphor-icons/react"
import { HttpError, type SessionView } from "@withnav/chat"
import { Button } from "@/components/ui/button"
import { Sheet, SheetClose, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet"
import { typo } from "../display/values"
import { EngineError } from "./api"
import {
  getAdminSettings, getAdminTimeZone, getConversationSettings, getRetention, listBackups,
  writeAdminSettings, writeAdminTimeZone, writeAutomaticBackups, writeConversationSettings, writeRetention,
} from "./admin-api"
import { getKnown, saveMemorySwitches } from "./conversation-client"
import { setOwnerZone } from "./owner-zone"
import { outcomeOf, record, useDraftOutcomes, type DraftOutcome } from "./persona-drafts"

/**
 * The settings changes the Coordinator prepared in a conversation with its `settings_draft` tool
 * (crates/assistant/src/settings_tools.rs): only a successful call's result is read, never what the model says about
 * it. A draft writes nothing. The owner's press saves it by the Administration page's own route, at the revision the
 * draft was made on, so a setting changed in between is refused and a draft already saved is never saved again.
 */
export type SettingsDraft = {
  call: string
  document: string
  title: string
  baseRevision: string | number
  changes: Record<string, unknown>
  lines: { name: string; before: string; after: string }[]
  applies: string
  warnings: string[]
  /** The runs whose erasure the sheet announced: what the press agrees to. */
  runs: number
}

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)
const DOCUMENTS = ["settings", "timezone", "conversations", "retention", "backups", "memory"]

/** The drafts of a conversation's successful `settings_draft` calls, oldest first. */
export function settingsDraftsIn(view: SessionView): SettingsDraft[] {
  const out: SettingsDraft[] = []
  for (const call of Object.values(view.tools)) {
    if (call.name !== "settings_draft" || call.status !== "ok" || !call.output) continue
    let parsed: unknown
    try { parsed = JSON.parse(call.output) } catch { continue }
    if (!isObject(parsed) || parsed.saved !== false || !isObject(parsed.draft)) continue
    const d = parsed.draft
    if (typeof d.document !== "string" || !DOCUMENTS.includes(d.document) || typeof d.title !== "string") continue
    if ((typeof d.base_revision !== "string" && typeof d.base_revision !== "number") || !isObject(d.changes) || !Array.isArray(d.lines)) continue
    out.push({
      call: call.id, document: d.document, title: d.title, baseRevision: d.base_revision, changes: d.changes,
      lines: d.lines.filter(isObject).map((l) => ({ name: String(l.name), before: String(l.before), after: String(l.after) })),
      applies: String(d.applies ?? ""), runs: typeof d.runs === "number" ? d.runs : 0,
      warnings: Array.isArray(d.warnings) ? d.warnings.filter((w): w is string => typeof w === "string") : [],
    })
  }
  return out
}

/** A document as the page's route gives it now: its revision, and the save of it with `changes`. */
type Present = { revision: string | number; save: (changes: Record<string, unknown>, runs: number) => Promise<number | void> }

async function present(document: string, onUnauthorized: () => void): Promise<Present> {
  if (document === "settings") {
    const s = await getAdminSettings()
    const pick = <T extends object>(from: T, changes: Record<string, unknown>) =>
      Object.fromEntries(Object.entries(from).map(([k, v]) => [k, k in changes ? changes[k] : v])) as T
    return { revision: s.revision, save: async (c) => { await writeAdminSettings(s.revision, s.telegram && pick(s.telegram, c), pick(s.auto_tasks, c)) } }
  }
  if (document === "timezone") {
    const s = await getAdminTimeZone()
    return { revision: s.revision, save: async (c) => { setOwnerZone((await writeAdminTimeZone(s.revision, String(c.timezone))).timezone) } }
  }
  if (document === "conversations") {
    const s = await getConversationSettings()
    const set = (name: "review" | "compaction_writer" | "chunk_tokens") => (s.set.includes(name) ? s[name] : null)
    return {
      revision: s.revision,
      save: async (c) => {
        await writeConversationSettings({
          revision: s.revision, review: set("review") as string | null, compaction_writer: set("compaction_writer") as string | null,
          chunk_tokens: set("chunk_tokens") as number | null, confirm_review: false, ...c,
        })
      },
    }
  }
  if (document === "retention") {
    const s = await getRetention()
    return {
      revision: s.revision,
      save: async (c, runs) => {
        const next = { enabled: s.enabled, days: s.days, ...c }
        const saved = await writeRetention(s.revision, next.enabled, next.days, runs)
        if ("unconfirmed" in saved) return saved.unconfirmed
      },
    }
  }
  if (document === "backups") {
    const s = (await listBackups()).automatic
    if (!s) throw new EngineError(200, "réglages des sauvegardes illisibles")
    return { revision: s.revision, save: async (c) => { await writeAutomaticBackups({ revision: s.revision, enabled: s.enabled, at: s.at, keep: s.keep, ...c }) } }
  }
  const { settings } = await getKnown(onUnauthorized)
  return {
    revision: settings.revision,
    save: async (c) => { await saveMemorySwitches({ revision: settings.revision, learn: settings.learn, read: settings.read, ...c }, onUnauthorized) },
  }
}

const STALE = "Ces réglages ont changé depuis cette proposition : elle ne peut plus être enregistrée. Demandez-en une autre au Coordinateur."
const REFUSED = "Refusé : ces réglages ont changé depuis cette proposition. Rien n’a été enregistré ; demandez-en une autre au Coordinateur."
const LOST = "Résultat inconnu : l’enregistrement a peut-être eu lieu. Il n’est pas renvoyé ; vérifiez dans Administration."
const DONE: Partial<Record<DraftOutcome, string>> = {
  saved: "Déjà enregistré depuis cette page.",
  dismissed: "Écarté : rien n’a été changé.",
  unknown: "Envoyé sans réponse lisible : il n’est pas renvoyé. Vérifiez dans Administration.",
}
const STATE: Partial<Record<DraftOutcome, string>> = { saved: "Enregistré", dismissed: "Écarté", unknown: "Résultat inconnu" }

// Whether a draft's revision was still the present one when this page last read it: unknown until then.
type Checked = "open" | "stale"
let checked: Record<string, Checked> = {}
const listeners = new Set<() => void>()
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }
const useChecked = () => useSyncExternalStore(subscribe, () => checked, () => checked)
function noteChecked(call: string, state: Checked) {
  checked = { ...checked, [call]: state }
  listeners.forEach((l) => l())
}

/** Whether the host answered that it saved nothing. A 5xx says nothing of it: the retention is written before its state
 * is read again for the answer. */
const refused = (e: unknown) =>
  (e instanceof EngineError && !e.unknown && (e.status ?? 0) >= 400 && (e.status ?? 0) < 500) || (e instanceof HttpError && e.status >= 400 && e.status < 500)

const signedOut = (e: unknown) => (e instanceof EngineError || e instanceof HttpError) && e.status === 401

/** One draft: what changes, before and after, then Enregistrer or Écarter. */
export function SettingsDraftSheet({ draft, conversation, onClose, onUnauthorized }: { draft: SettingsDraft; conversation: string; onClose: () => void; onUnauthorized: () => void }) {
  const all = useDraftOutcomes()
  const outcome = outcomeOf(all, conversation, draft.call)
  const [current, setCurrent] = useState<"checking" | "open" | "stale" | { error: string }>("checking")
  const [notice, setNotice] = useState<{ text: string; bad: boolean } | null>(null)
  const [busy, setBusy] = useState(false)
  const check = useCallback(async () => {
    try {
      const now = await present(draft.document, onUnauthorized)
      const state = now.revision === draft.baseRevision ? "open" : "stale"
      noteChecked(`${conversation}:${draft.call}`, state)
      setCurrent(state)
    } catch (e) {
      if (signedOut(e)) onUnauthorized()
      else setCurrent({ error: e instanceof Error ? e.message : String(e) })
    }
  }, [draft, conversation, onUnauthorized])
  useEffect(() => { void check() }, [check])

  const save = async () => {
    setBusy(true)
    setNotice(null)
    let sent = false
    try {
      const now = await present(draft.document, onUnauthorized)
      if (now.revision !== draft.baseRevision) return setCurrent("stale")
      sent = true
      const more = await now.save(draft.changes, draft.runs)
      if (typeof more === "number") {
        setNotice({ bad: true, text: `Rien n’a été enregistré : ce sont maintenant ${more} exécutions qui seraient effacées. Demandez une nouvelle proposition au Coordinateur.` })
        return
      }
      record(conversation, draft.call, "saved")
      setNotice({ bad: false, text: `Enregistré. S’applique : ${draft.applies}.` })
    } catch (e) {
      const code = e instanceof EngineError ? e.code : e instanceof HttpError ? e.reason : null
      if (signedOut(e)) onUnauthorized()
      else if (code === "settings_changed") setNotice({ bad: true, text: REFUSED })
      else if (sent && !refused(e)) {
        // No answer, or a success that cannot be read: it may have happened, never send it again from here.
        record(conversation, draft.call, "unknown")
        setNotice({ bad: true, text: LOST })
      } else setNotice({ bad: true, text: `Non enregistré : ${e instanceof Error ? e.message : String(e)}.` })
      void check()
    } finally { setBusy(false) }
  }

  return (
    <Sheet open onOpenChange={(open) => { if (!open) onClose() }}>
      <SheetContent side="right" showCloseButton={false} data-section="settings-draft-sheet" className="w-[min(32rem,100vw)] gap-0 overflow-auto bg-background p-0 sm:max-w-[32rem]">
        <SheetHeader className="flex-row items-center justify-between border-b py-1 pr-1.5 pl-4">
          <SheetTitle className="font-semibold">{typo(`Réglages proposés : ${draft.title}`)}</SheetTitle>
          <SheetClose render={<Button variant="ghost" size="icon" aria-label="Fermer" data-action="settings-draft-close" />}><XIcon aria-hidden /></SheetClose>
        </SheetHeader>
        <article data-settings-draft-call={draft.call} className="flex flex-col gap-3 p-4">
          <p className="m-0 text-meta text-muted-foreground">{typo("Préparé par le Coordinateur. Rien ne change tant que vous n’enregistrez pas vous-même ; un message dans la conversation ne vaut pas accord.")}</p>
          <dl aria-label="Changements proposés" className="m-0 flex flex-col gap-2.5 rounded-xl border bg-card p-3.5">
            {draft.lines.map((l) => (
              <div key={l.name} className="[overflow-wrap:anywhere]">
                <dt className="font-medium">{typo(l.name)}</dt>
                <dd className="m-0"><span className="text-muted-foreground">{typo("Avant : ")}</span>{typo(l.before)}</dd>
                <dd className="m-0"><span className="text-muted-foreground">{typo("Après : ")}</span>{typo(l.after)}</dd>
              </div>
            ))}
          </dl>
          {draft.warnings.map((w) => <p key={w} className="m-0 text-meta text-warn">{typo(w)}</p>)}
          <p className="m-0 text-meta"><span className="text-muted-foreground">{typo("S’applique : ")}</span>{draft.applies}</p>
          {!outcome && current === "stale" && <p role="alert" className="m-0 text-meta text-warn">{typo(STALE)}</p>}
          {!outcome && typeof current === "object" && <p role="alert" className="m-0 text-meta text-destructive">{typo(`Réglages illisibles (${current.error}) : l’état de cette proposition n’est pas connu.`)}</p>}
          {notice && <p role="status" className={notice.bad ? "m-0 text-destructive" : "m-0 text-accent-text"}>{typo(notice.text)}</p>}
          {!notice && outcome && <p role="status" className="m-0 text-muted-foreground">{typo(DONE[outcome] ?? "")}</p>}
          {!outcome && (
            <div className="flex flex-wrap gap-2">
              <Button data-action="settings-draft-save" className="pointer-coarse:min-h-11" disabled={busy || current !== "open"} onClick={() => void save()}><CheckIcon aria-hidden />{busy ? "Enregistrement…" : "Enregistrer"}</Button>
              <Button variant="outline" data-action="settings-draft-dismiss" className="pointer-coarse:min-h-11" disabled={busy} onClick={() => { record(conversation, draft.call, "dismissed"); onClose() }}>Écarter</Button>
            </div>
          )}
        </article>
      </SheetContent>
    </Sheet>
  )
}

/** A draft in the conversation's context, opening its sheet; done ones say what became of them. */
export function SettingsDraftItem({ draft, conversation, outcome, onOpen }: { draft: SettingsDraft; conversation: string; outcome: DraftOutcome | undefined; onOpen: () => void }) {
  const seen = useChecked()[`${conversation}:${draft.call}`]
  const state = (outcome && STATE[outcome]) ?? (seen === "open" ? "À relire" : seen === "stale" ? "Plus à jour" : "À vérifier")
  return (
    <button type="button" data-action="settings-draft-open" data-settings-draft-call={draft.call} onClick={onOpen}
      className="flex w-full items-start gap-2 rounded-lg border bg-card p-2.5 text-left text-foreground hover:border-foreground/30">
      <SlidersHorizontalIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-warn" />
      <div className="min-w-0">
        <div className="font-medium [overflow-wrap:anywhere]">{typo(`Réglages proposés : ${draft.title}`)}</div>
        <div className="text-muted-foreground">{typo(state)}</div>
      </div>
    </button>
  )
}
