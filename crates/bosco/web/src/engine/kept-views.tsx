import { useId, useState, type ReactNode } from "react"
import { ArrowClockwiseIcon, ChatsCircleIcon, FrameCornersIcon, PencilSimpleIcon, SunHorizonIcon, TrashIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { AnswerView } from "../display/display"
import { words } from "../display/values"
import { H2 } from "../ui"
import { EngineError, changeKept, orMaybeDone, reasonOf, refreshKept, removeKept, type KeptDisplay } from "./api"
import { threadHref } from "./chat-route"
import { refreshKeptList, useKept } from "./kept"
import { nameOf } from "./persona"
import { atFr, everyFr } from "./reminder-views"

/**
 * What a kept answer is, and of when: the date of its figures is never left to be guessed, and the day he kept it is
 * another one.
 */
function stateFr(k: KeptDisplay): string {
  const day = (iso: string) => words(iso).split(" à ")[0]
  const later = k.created_at > k.read_at && day(k.created_at) !== day(k.read_at) ? `, gardée le ${day(k.created_at)}` : ""
  const read = `lue le ${words(k.read_at)}${later}`
  if (k.mode === "as_is") return `Copie ${read}`
  if (k.mode === "recomputed") return `Recalculée sans modèle, ${read}`
  const next = k.scheduled_task?.state === "active" && k.scheduled_task.every_minutes
    ? `${everyFr(k.scheduled_task.every_minutes)}, prochaine fois ${atFr(k.scheduled_task.next_due_at)}`
    : k.scheduled_task ? "arrêtée dans vos tâches programmées" : "quand vous appuyez"
  return `L${read.slice(1)} · redemandée : ${next[0].toLowerCase()}${next.slice(1)}`
}

/** One kept answer, with what the owner can do of it. The bar is Bosco's: nothing the answer holds can look like it. */
function KeptAnswer({ kept, page }: { kept: KeptDisplay; page?: boolean }) {
  const id = useId()
  const [edit, setEdit] = useState<"name" | "remove" | null>(null)
  const [name, setName] = useState(kept.name)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const run = async (what: string, act: () => Promise<unknown>) => {
    setBusy(true)
    setError(null)
    try { await act(); setEdit(null) } catch (e) {
      const why = e instanceof EngineError && e.fields.length ? e.fields.map((f) => f.message).join(" ; ") : reasonOf(e)
      setError(orMaybeDone(e, `${what} : ${why}.`))
    }
    await refreshKeptList()
    setBusy(false)
  }
  const { answer } = kept
  const title = answer.display.title === kept.name ? "" : answer.display.title
  const Heading = page ? "h1" : "h3"
  return (
    <article aria-labelledby={id} data-kept={kept.id} className="@container flex min-w-0 flex-col gap-3 rounded-xl border bg-card p-4 text-card-foreground">
      <header className="flex flex-wrap items-start gap-x-3 gap-y-1">
        <div className="flex min-w-0 flex-[1_1_14rem] flex-col gap-0.5">
          <Heading id={id} className={cn("m-0 font-heading font-semibold tracking-tight [overflow-wrap:anywhere]", page ? "text-title" : "text-lead")}>{kept.name}</Heading>
          <p className="m-0 text-meta text-muted-foreground">{kept.unreadable ? "Illisible" : stateFr(kept)}</p>
        </div>
        {kept.mode !== "as_is" && (
          <Button size="sm" variant="outline" disabled={busy || kept.refreshing} data-action="kept-refresh" aria-label={kept.refreshing ? `Relecture en cours de ${kept.name}` : `Actualiser ${kept.name}`} onClick={() => void run("Pas actualisée", () => refreshKept(kept.id))}>
            <ArrowClockwiseIcon aria-hidden className={cn(kept.refreshing && "animate-spin motion-reduce:animate-none")} />{kept.refreshing ? "Relecture…" : "Actualiser"}
          </Button>
        )}
      </header>
      {kept.failure && <p role="status" className="m-0 rounded-md bg-warn/10 px-3 py-2 text-foreground [overflow-wrap:anywhere]">Rien de plus récent {atFr(kept.failure.at)} : {kept.failure.reason} Ce qui suit reste de la lecture précédente.</p>}
      {kept.unreadable ? <p role="status" className="m-0">Cette réponse gardée ne peut plus être lue. Vous pouvez la retirer ; la conversation garde la réponse d’origine.</p>
        : <AnswerView answer={{ ...answer, display: { ...answer.display, title } }} named={nameOf(answer.author)} />}
      {edit === "name" ? (
        <form className="flex flex-wrap items-center gap-2" onSubmit={(e) => { e.preventDefault(); void run("Pas renommée", () => changeKept(kept.id, { name: name.trim() })) }}>
          <Input aria-label="Nouveau nom" value={name} maxLength={120} autoFocus className="min-w-0 flex-[1_1_12rem]" onChange={(e) => setName(e.currentTarget.value)} />
          <Button size="sm" type="submit" disabled={busy || !name.trim()}>Enregistrer</Button>
          <Button size="sm" type="button" variant="ghost" onClick={() => { setEdit(null); setName(kept.name) }}>Annuler</Button>
        </form>
      ) : edit === "remove" ? (
        <div role="group" aria-label={`Retirer ${kept.name}`} className="flex flex-wrap items-center gap-2">
          <span className="min-w-0 flex-[1_1_12rem]">{kept.scheduled_task?.state === "active" ? "Elle ne sera plus redemandée. " : ""}La conversation garde la réponse d’origine.</span>
          <Button size="sm" variant="destructive" disabled={busy} data-action="kept-remove" onClick={() => void run("Pas retirée", () => removeKept(kept.id))}>Oui, retirer</Button>
          <Button size="sm" variant="ghost" onClick={() => setEdit(null)}>Non</Button>
        </div>
      ) : (
        <div className="-mx-2 flex flex-wrap items-center gap-x-1">
          <Act icon={<PencilSimpleIcon aria-hidden />} label={`Renommer ${kept.name}`} onClick={() => setEdit("name")}>Renommer</Act>
          <Act icon={page ? <SunHorizonIcon aria-hidden /> : <FrameCornersIcon aria-hidden />} label={page ? `Mettre ${kept.name} sur Aujourd’hui` : `Donner une page à ${kept.name}`} disabled={busy}
            onClick={() => void run("Pas déplacée", () => changeKept(kept.id, { place: page ? "today" : "page" }))}>{page ? "Sur Aujourd’hui" : "Donner une page"}</Act>
          <Button size="sm" variant="ghost" render={<a href={threadHref({ persona: kept.source.persona, id: kept.source.conversation })} />}><ChatsCircleIcon aria-hidden />Conversation</Button>
          <Act icon={<TrashIcon aria-hidden />} label={`Retirer ${kept.name}`} onClick={() => setEdit("remove")}>Retirer</Act>
        </div>
      )}
      {error && <p role="alert" className="m-0 text-destructive [overflow-wrap:anywhere]">{error}</p>}
    </article>
  )
}

const Act = ({ icon, label, disabled, onClick, children }: { icon: ReactNode; label: string; disabled?: boolean; onClick: () => void; children: ReactNode }) => (
  <Button size="sm" variant="ghost" aria-label={label} disabled={disabled} onClick={onClick}>{icon}{children}</Button>
)

/** The answers the owner put on Aujourd'hui, after what waits for him. */
export function KeptToday() {
  const { kept, error } = useKept()
  const here = kept.filter((k) => k.place === "today")
  if (!here.length && !(error && kept.length)) return null
  return (
    <section aria-labelledby="e-kept" data-section="kept" className="flex flex-col gap-2">
      <H2 id="e-kept" count={here.length}>Gardé</H2>
      {error && <p role="status" className="m-0 text-meta text-muted-foreground">Pas relu ({error}) : la vue montre la dernière lecture réussie.</p>}
      {here.map((k) => <KeptAnswer key={k.id} kept={k} />)}
    </section>
  )
}

/** A kept answer on a page of its own. */
export const KeptPage = ({ kept }: { kept: KeptDisplay }) => <div className="mx-auto w-full max-w-4xl p-4 @3xl:p-6"><KeptAnswer key={kept.id} kept={kept} page /></div>
