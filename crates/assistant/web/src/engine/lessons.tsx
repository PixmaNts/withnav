import { useId, useState, type FormEvent } from "react"
import { cn } from "cn"
import { HttpError } from "@withnav/chat"
import { Button } from "@/components/ui/button"
import { Textarea } from "@/components/ui/textarea"
import { Pill } from "../ui"
import { SELECT } from "./admin/parts"
import { threadHref } from "./chat-route"
import { correctEntry, forgetEntry, type KnownEntry } from "./conversation-client"
import { ownerZone } from "./owner-zone"
import { nameOf } from "./persona-names"

/** The longest entry the server takes. */
export const MAX_ENTRY_CHARS = 1000

const dateFr = (iso: string) => {
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleDateString("fr-FR", { timeZone: ownerZone(), day: "numeric", month: "short", year: "numeric" })
}

/** Why the server did not take a change, in the owner's words. */
export function refusalFr(e: unknown): string {
  if (e instanceof HttpError && e.reason === "memory_changed") return "cette entrée a changé entre-temps : relisez-la avant de la corriger"
  if (e instanceof HttpError && e.status === 404) return "elle n’est plus là, ou ce persona n’existe plus"
  if (e instanceof HttpError && e.reason === "settings_changed") return "les réglages ont changé entre-temps : ils viennent d’être relus"
  return e instanceof Error ? e.message : String(e)
}

/** Whom an entry is for: every persona, or one. */
export function AudienceSelect({ id, label, value, personas, onChange }: { id: string; label: string; value: string | null; personas: string[]; onChange: (persona: string | null) => void }) {
  return (
    <span className="flex min-w-0 items-center gap-2">
      <label htmlFor={id} className="text-meta text-muted-foreground">{label}</label>
      <select id={id} className={cn(SELECT, "w-auto min-w-0")} value={value ?? ""} onChange={(e) => onChange(e.currentTarget.value || null)}>
        <option value="">tous les personas</option>
        {[...new Set([...personas, ...(value ? [value] : [])])].map((p) => <option key={p} value={p}>{nameOf(p)} seulement</option>)}
      </select>
    </span>
  )
}

/**
 * What is known of the owner, one entry per line with his words, its date and its origin, and the two actions: forget
 * it, correct it. The list belongs to the caller: `onChange` gives the entry as it is now, or null once forgotten.
 */
export function LessonList({ label, lessons, personas, onChange, onUnauthorized }: {
  label: string; lessons: KnownEntry[]; personas: string[]; onChange: (id: string, now: KnownEntry | null) => void; onUnauthorized: () => void
}) {
  return (
    <ul aria-label={label} className="m-0 list-none divide-y rounded-xl border bg-card p-0">
      {lessons.map((l) => <Lesson key={l.id} lesson={l} personas={personas} onChange={(now) => onChange(l.id, now)} onUnauthorized={onUnauthorized} />)}
    </ul>
  )
}

function Lesson({ lesson: l, personas, onChange, onUnauthorized }: { lesson: KnownEntry; personas: string[]; onChange: (now: KnownEntry | null) => void; onUnauthorized: () => void }) {
  const [draft, setDraft] = useState<{ text: string; persona: string | null } | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const id = useId()
  const attempt = async (work: () => Promise<KnownEntry | null>, what: string) => {
    setBusy(true)
    setError(null)
    try {
      const now = await work()
      setDraft(null)
      onChange(now)
    } catch (e) {
      setError(`${what} : ${refusalFr(e)}.`)
    } finally { setBusy(false) }
  }
  const save = (event: FormEvent) => {
    event.preventDefault()
    if (draft && draft.text.trim()) void attempt(() => correctEntry(l, draft.text.trim(), draft.persona, onUnauthorized), "Non corrigé")
  }
  const from = l.conversation
  return (
    <li data-lesson={l.id} className="flex flex-col gap-1.5 px-3.5 py-3">
      {draft ? (
        <form className="flex flex-col gap-2" onSubmit={save}>
          <label htmlFor={`${id}-text`} className="text-meta text-muted-foreground">Ce que Bosco doit retenir</label>
          <Textarea id={`${id}-text`} autoFocus maxLength={MAX_ENTRY_CHARS} className="min-h-14" value={draft.text} onChange={(e) => { const text = e.currentTarget.value; setDraft((d) => d && { ...d, text }) }} />
          <div className="flex flex-wrap items-center gap-2">
            <AudienceSelect id={`${id}-for`} label="Pour" value={draft.persona} personas={personas} onChange={(persona) => setDraft((d) => d && { ...d, persona })} />
            <span className="ml-auto flex gap-2">
              <Button type="button" size="sm" variant="ghost" onClick={() => { setDraft(null); setError(null) }}>Annuler</Button>
              <Button type="submit" size="sm" disabled={busy || !draft.text.trim()}>Enregistrer</Button>
            </span>
          </div>
        </form>
      ) : <p className="m-0 leading-relaxed whitespace-pre-wrap [overflow-wrap:anywhere]">{l.text}</p>}
      {l.quote && <p className="m-0 border-l-2 border-muted-foreground/30 pl-2 text-meta text-muted-foreground [overflow-wrap:anywhere]">Vos mots : « {l.quote} »</p>}
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1.5 text-meta text-muted-foreground">
        <span>
          {l.source === "owner" ? (from ? "Corrigé par vous" : "Écrit par vous") : l.source === "persona" ? "Noté à votre demande" : "Compris"} le {dateFr(l.updated_at)}
          {from && <>, <a className="text-info no-underline hover:underline" href={threadHref({ persona: from.persona, id: from.id, ...(from.seq !== undefined ? { message: `m:${from.seq}` } : {}) })}>conversation avec {nameOf(from.persona)}</a></>}
        </span>
        <Pill>{l.persona ? `${nameOf(l.persona)} seulement` : "Tous les personas"}</Pill>
        {!draft && (
          <span className="ml-auto flex gap-1">
            <Button size="sm" variant="ghost" className="pointer-coarse:min-h-11" disabled={busy} aria-label={`Corriger : ${l.text}`} onClick={() => setDraft({ text: l.text, persona: l.persona })}>Corriger</Button>
            <Button size="sm" variant="ghost" className="pointer-coarse:min-h-11" disabled={busy} aria-label={`Oublier : ${l.text}`} onClick={() => void attempt(async () => { await forgetEntry(l.id, onUnauthorized); return null }, "Non oublié")}>Oublier</Button>
          </span>
        )}
      </div>
      {error && <p role="alert" className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">{error}</p>}
    </li>
  )
}
