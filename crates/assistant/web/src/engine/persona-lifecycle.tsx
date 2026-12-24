import { useCallback, useId, useRef, useState } from "react"
import { ArrowCounterClockwiseIcon, ClockCountdownIcon, PauseIcon, PlayIcon, TrashIcon, WarningIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Field, FieldDescription, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import {
  EngineError, deletePersona, dismissDeletion, pausePersona, personaDeletion, restorePersona, resumePersona,
  type DeletionBlocker, type KeptFolder, type PersonaChange, type PersonaDeletion,
} from "./api"
import { FoldSummary } from "./admin/parts"
import { DEFAULT_PERSONA } from "./persona"
import { nameOf } from "./persona-names"

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n > 1 ? many : one}`
const reasonOf = (e: unknown) => (e instanceof EngineError ? (e.code ?? (e.status === null ? "réseau" : `HTTP ${e.status}`)) : String(e))
const signedOut = (e: unknown) => e instanceof EngineError && e.status === 401

/** Pausing and resuming a persona. Acts at once, apart from the definition's Save, and says exactly what a pause does. */
export function PauseSection({ persona, paused, onPaused, onUnauthorized }: { persona: string; paused: boolean; onPaused: (paused: boolean) => void; onUnauthorized: () => void }) {
  const id = useId()
  const [busy, setBusy] = useState(false)
  const [note, setNote] = useState<{ text: string; bad: boolean } | null>(null)
  const name = nameOf(persona)
  const toggle = async () => {
    setBusy(true)
    setNote(null)
    try {
      const done = await (paused ? resumePersona : pausePersona)(persona)
      onPaused(done.paused)
      setNote({ bad: false, text: done.paused ? `${name} est en pause.` : `${name} a repris.${done.released > 0 ? ` ${plural(done.released, "exécution")} de workflow retenue${done.released > 1 ? "s" : ""} pendant la pause ${done.released > 1 ? "sont remises" : "est remise"} en file.` : ""}` })
    } catch (e) {
      if (signedOut(e)) { onUnauthorized(); return }
      setNote({ bad: true, text: e instanceof EngineError && e.unknown ? "Résultat inconnu : relisez la page pour voir si la pause a changé." : `La pause n’a pas changé (${reasonOf(e)}).` })
    } finally { setBusy(false) }
  }
  return (
    <section aria-labelledby={id} data-section="persona-pause" className="flex flex-col gap-3 border-t py-5.5">
      <h2 id={id} className="m-0 text-lead font-semibold">Pause</h2>
      <p className="m-0 text-muted-foreground">
        {paused ? <strong className="font-medium text-warn">{name} est en pause. </strong> : null}
        En pause, aucune tâche, mission ni étape de workflow ne démarre pour {name}, même après un redémarrage, et vos nouveaux messages lui sont refusés, ici comme sur Telegram. Une réponse en cours va jusqu’au bout, une étape de workflow aussi, et ses conversations restent lisibles.
      </p>
      <p className="m-0 text-meta text-muted-foreground">
        À la reprise, ses tâches et les évènements reçus entre-temps repartent, une mission unique échue part dans la minute, et une mission répétée attend sa prochaine échéance. Une exécution de workflow déjà en file ou commencée attend entre deux étapes et continue à la reprise, sans perdre de son temps alloué.
      </p>
      <div className="flex flex-wrap items-center gap-3">
        <Button variant="outline" className="pointer-coarse:min-h-11" disabled={busy} data-action="persona-pause" onClick={() => void toggle()}>
          {paused ? <><PlayIcon aria-hidden />Reprendre</> : <><PauseIcon aria-hidden />Mettre en pause</>}
        </Button>
        {note && <p role={note.bad ? "alert" : "status"} className={note.bad ? "m-0 text-destructive" : "m-0 text-accent-text"}>{note.text}</p>}
      </div>
    </section>
  )
}

/** A size in the units the owner reads: 2,6 Mo. */
function sizeOf(bytes: number) {
  const units = ["octets", "ko", "Mo", "Go", "To"]
  let value = bytes, at = 0
  while (value >= 1000 && at < units.length - 1) { value /= 1000; at++ }
  return `${value.toLocaleString("fr-FR", { maximumFractionDigits: at === 0 ? 0 : 1 })} ${units[at]}`
}

const KEPT_FR: Record<string, string> = {
  elsewhere: "vous avez choisi ce dossier",
  moved: "bosco.json place les dossiers des personas à un endroit que vous avez choisi",
  link: "c’est un lien vers un autre dossier",
  overlap: "un autre persona, Bosco ou un dépôt Git l’utilise aussi",
  mount: "un autre disque y est monté",
  unreadable: "son contenu n’a pas pu être lu en entier",
  replaced: "un autre dossier a pris la place de celui que vous aviez accepté d’effacer",
  foreign: "il contient autre chose que ce que Bosco y a mis",
  not_a_file: "un fichier était attendu à cet endroit",
  assignment: "le modèle attribué à ce persona n’a pas pu en être retiré",
}

function KeptLine({ kept }: { kept: KeptFolder }) {
  return (
    <li className="[overflow-wrap:anywhere]">
      <code className="font-mono text-meta">{kept.path}</code> est laissé en place : {KEPT_FR[kept.code] ?? kept.detail}.
      {kept.code !== "elsewhere" && kept.detail && <span className="text-meta text-muted-foreground"> ({kept.detail})</span>}
    </li>
  )
}

/** Each cause, and what to do about it first. */
const BLOCKER_FR: Record<string, string> = {
  turn_running: "Une conversation travaille encore ou attend votre réponse. Arrêtez-la, ou attendez sa fin.",
  task_running: "Une tâche est en cours. Arrêtez-la dans Travail, ou attendez sa fin :",
  workflow: "Un workflow approuvé passe par ce persona. Demandez au Coordinateur une version qui en désigne un autre, puis approuvez-la :",
  mission: "Une mission est programmée. Arrêtez-la dans Travail :",
  telegram_topic: "Un topic Telegram parle à ce persona. Donnez-le à un autre, ou retirez-le, dans telegram.json :",
  telegram_unreadable: "telegram.json est illisible : un topic parle peut-être à ce persona. Corrigez d’abord le fichier.",
}

function BlockerLine({ blocker }: { blocker: DeletionBlocker }) {
  return (
    <li className="[overflow-wrap:anywhere]">
      {BLOCKER_FR[blocker.code] ?? blocker.message}{" "}
      {blocker.items.map((item, at) => (
        <span key={item.id}>{at > 0 && ", "}
          {blocker.code === "workflow" ? <a className="text-info hover:underline" href={`#workflows/${encodeURIComponent(item.id)}`}>{item.title}</a>
            : <span className="font-medium">{blocker.code === "telegram_topic" ? item.id : item.title}</span>}
        </span>
      ))}
    </li>
  )
}

type Read = { status: "closed" } | { status: "loading" } | { status: "error"; error: string } | { status: "ready"; view: PersonaDeletion }

/**
 * Deleting a persona: folded, read only once opened, and never sent before the owner typed the persona's id under the
 * list of what is erased. What prevents it replaces the confirmation, so the button is never dead without a reason.
 */
export function DeleteSection({ persona, onDeleted, onUnauthorized }: { persona: string; onDeleted: () => void; onUnauthorized: () => void }) {
  const id = useId()
  const [read, setRead] = useState<Read>({ status: "closed" })
  const [typed, setTyped] = useState("")
  const [busy, setBusy] = useState(false)
  const [refusal, setRefusal] = useState<string | null>(null)
  const load = useCallback(async () => {
    setRead({ status: "loading" })
    try {
      setRead({ status: "ready", view: await personaDeletion(persona) })
    } catch (e) {
      if (signedOut(e)) { onUnauthorized(); return }
      setRead({ status: "error", error: reasonOf(e) })
    }
  }, [persona, onUnauthorized])
  const remove = async (view: PersonaDeletion) => {
    setBusy(true)
    setRefusal(null)
    try {
      await deletePersona(persona, typed, view.folder?.path ?? null)
      onDeleted()
    } catch (e) {
      if (signedOut(e)) { onUnauthorized(); return }
      setTyped("")
      if (e instanceof EngineError && e.unknown) setRefusal("Résultat inconnu : la suppression a peut-être eu lieu. Rechargez la page avant de recommencer.")
      else if (e instanceof EngineError && (e.code === "persona_in_use" || e.code === "deletion_changed")) {
        setRefusal("Rien n’a été supprimé : la situation a changé depuis cette liste. Elle a été relue, vérifiez-la.")
        await load()
      } else setRefusal(`Rien n’a été supprimé (${reasonOf(e)}).`)
    } finally { setBusy(false) }
  }
  const heading = <h2 id={id} className="m-0 text-lead font-semibold">Supprimer ce persona</h2>
  if (persona === DEFAULT_PERSONA) return (
    <section aria-labelledby={id} className="flex flex-col gap-3 border-t py-5.5">
      {heading}
      <p className="m-0 text-muted-foreground">Le Coordinateur ne peut pas être supprimé : Bosco ne fonctionne pas sans lui.</p>
    </section>
  )
  return (
    <section aria-labelledby={id} data-section="persona-delete" className="flex flex-col gap-3 border-t py-5.5">
      {heading}
      <p className="m-0 text-muted-foreground">Efface pour de bon ses conversations, sa mémoire et ses fichiers. La liste exacte s’affiche avant toute confirmation.</p>
      <details onToggle={(ev) => { if (ev.currentTarget.open && read.status === "closed") void load() }}>
        <FoldSummary>Voir ce qui serait effacé</FoldSummary>
        <div className="mt-3 flex flex-col gap-3">
          {refusal && <p role="alert" className="m-0 text-destructive">{refusal}</p>}
          {read.status === "loading" && <p className="m-0 text-muted-foreground">Lecture…</p>}
          {read.status === "error" && (
            <div className="flex flex-wrap items-center gap-3">
              <p role="alert" className="m-0 text-destructive">Ce qui serait effacé n’a pas pu être lu ({read.error}) : la suppression n’est pas proposée.</p>
              <Button variant="outline" onClick={() => void load()}>Relire</Button>
            </div>
          )}
          {read.status === "ready" && <Deletion key={persona} persona={persona} view={read.view} typed={typed} busy={busy} onTyped={setTyped} onReread={() => void load()} onRemove={() => void remove(read.view)} />}
        </div>
      </details>
    </section>
  )
}

function Deletion({ persona, view, typed, busy, onTyped, onReread, onRemove }: { persona: string; view: PersonaDeletion; typed: string; busy: boolean; onTyped: (v: string) => void; onReread: () => void; onRemove: () => void }) {
  const field = useId()
  const hint = useId()
  const confirmed = typed === persona
  if (view.blockers.length > 0) return (
    <div className="flex flex-col items-start gap-2.5 rounded-xl border border-warn/50 bg-warn/6 px-3.5 py-3">
      <p className="m-0 flex items-center gap-2 font-medium"><WarningIcon aria-hidden className="size-4 shrink-0 text-warn" />Suppression impossible pour l’instant</p>
      <ul className="m-0 flex list-disc flex-col gap-1.5 pl-5">{view.blockers.map((b) => <BlockerLine key={b.code} blocker={b} />)}</ul>
      <Button variant="outline" onClick={onReread}><ArrowCounterClockwiseIcon aria-hidden />Vérifier de nouveau</Button>
    </div>
  )
  return (
    <div className="flex flex-col gap-3.5 rounded-xl border border-destructive/50 px-3.5 py-3">
      <div>
        <p className="m-0 font-medium">Effacé pour de bon</p>
        <ul className="m-0 mt-1 flex list-disc flex-col gap-1 pl-5">
          <li>{plural(view.conversations, "conversation")}</li>
          <li>{view.facts > 1 ? `${view.facts} faits retenus` : `${view.facts} fait retenu`}, y compris ceux que vous aviez retirés avant la version 0.13, que Bosco gardait encore</li>
          <li className="[overflow-wrap:anywhere]">{view.folder
            ? <>son dossier <code className="font-mono text-meta">{view.folder.path}</code> : {plural(view.folder.files, "fichier")}, {sizeOf(view.folder.bytes)}{view.folder.links > 0 && ` ; ${plural(view.folder.links, "lien")}, sans toucher à ce ${view.folder.links > 1 ? "qu’ils désignent" : "qu’il désigne"}`}. Les fichiers qu’il y ajoute d’ici au redémarrage seront effacés aussi</>
            : "aucun dossier"}</li>
          <li>sa définition, le modèle que l’administration lui attribue, ses règles « toujours » et ses droits d’appeler des workflows</li>
        </ul>
      </div>
      <div>
        <p className="m-0 font-medium">Conservé</p>
        <ul className="m-0 mt-1 flex list-disc flex-col gap-1 pl-5">
          {view.kept.map((k) => <KeptLine key={k.path} kept={k} />)}
          {view.open_tasks > 0 && <li>{plural(view.open_tasks, "tâche ouverte", "tâches ouvertes")}, qui vous revien{view.open_tasks > 1 ? "nent" : "t"}</li>}
          <li>ses tâches finies et l’historique des exécutions, à son nom</li>
          <li>les sauvegardes déjà faites, qui contiennent encore ses données, et les journaux techniques de Bosco</li>
        </ul>
      </div>
      <p className="m-0">Le persona disparaît aussitôt. Ses données sont effacées au prochain démarrage de Bosco : sa base de conversations reste ouverte jusque-là.{view.builtin && " C’est un persona fourni : vous pourrez le rétablir avec sa définition d’origine, sans ses données."}</p>
      <Field className="max-w-md">
        <FieldLabel htmlFor={field}>Tapez {persona} pour confirmer</FieldLabel>
        <Input id={field} className="font-mono" autoComplete="off" autoCapitalize="none" spellCheck={false} value={typed} aria-describedby={hint} onChange={(ev) => onTyped(ev.currentTarget.value)} />
        <FieldDescription id={hint}>{confirmed ? "Confirmé : le bouton supprime sans autre question." : "Le bouton s’active quand l’identifiant est tapé exactement."}</FieldDescription>
      </Field>
      <div><Button variant="destructive" className="pointer-coarse:min-h-11" disabled={!confirmed || busy} aria-describedby={hint} data-action="persona-delete" onClick={onRemove}><TrashIcon aria-hidden />{busy ? "Suppression…" : "Supprimer définitivement"}</Button></div>
    </div>
  )
}

function changeText(c: PersonaChange) {
  if (c.state === "created") return c.builtin ? "est ajouté avec sa définition d’origine : il sera servi au prochain démarrage de Bosco." : "est créé : il sera servi au prochain démarrage de Bosco."
  if (c.state === "pending_restart") return "est supprimé : ses conversations, sa mémoire et ses fichiers seront effacés au prochain démarrage de Bosco."
  if (c.state === "failed") return `est supprimé, mais sa suppression n’est pas terminée (${c.error ?? "raison inconnue"}). Le prochain démarrage réessaie.`
  if (c.state === "unmatched") return `est marqué comme supprimé, mais cette suppression n’a pas été confirmée dans cette installation : la marque vient d’une sauvegarde restaurée, ou d’un fichier écrit à la main${c.error ? ` (${c.error})` : ""}. Rien n’est effacé, et ce persona n’est pas servi. Gardez-le, ou gardez-le puis supprimez-le de nouveau après le redémarrage.`
  if (c.state === "kept") return "est supprimé."
  return "est un persona fourni que vous avez supprimé."
}

/** What each built-in persona is for, for someone who never had it. */
const FOR: Record<string, string> = {
  budget: "Raisonne sur les chiffres que vous lui donnez.",
  ops: "Prépare un travail technique : il planifie, il n’exécute rien.",
  shopper: "Compare des achats : il n’achète jamais.",
}

/** What the running assistant does not reflect yet: personas created, restored or deleted, and those to restore. */
export function PersonaChanges({ changes, onChanged, onUnauthorized }: { changes: PersonaChange[]; onChanged: () => void; onUnauthorized: () => void }) {
  const id = useId()
  const [error, setError] = useState<string | null>(null)
  const [note, setNote] = useState<string | null>(null)
  const busy = useRef(false)
  const said = note && <p role="status" className="m-0 text-accent-text">{note}</p>
  if (changes.length === 0) return note ? <div className="border-b bg-muted/40 px-4 py-3">{said}</div> : null
  const dismiss = async (c: PersonaChange) => {
    if (busy.current) return
    busy.current = true
    setError(null)
    setNote(null)
    try {
      await dismissDeletion(c.persona)
      if (c.state === "unmatched") setNote(`${nameOf(c.persona)} est gardé : il sera servi au prochain démarrage de Bosco. Les tâches qu’une suppression vous avait déjà rendues restent à vous.`)
      onChanged()
    } catch (e) {
      if (signedOut(e)) { onUnauthorized(); return }
      setError(e instanceof EngineError && e.code === "not_a_file" ? `${nameOf(c.persona)} : un dossier ou un lien occupe la place d’un fichier de Bosco ; déplacez-le à la main d’abord.`
        : `${nameOf(c.persona)} : rien n’a changé (${reasonOf(e)}).`)
    } finally { busy.current = false }
  }
  const restore = async (persona: string, failed = "rétabli") => {
    if (busy.current) return
    busy.current = true
    setError(null)
    try {
      await restorePersona(persona)
      onChanged()
    } catch (e) {
      if (signedOut(e)) { onUnauthorized(); return }
      setError(`${nameOf(persona)} n’a pas été ${failed} (${reasonOf(e)}).`)
    } finally { busy.current = false }
  }
  const offered = changes.filter((c) => c.state === "available")
  const waiting = changes.filter((c) => c.state !== "available")
  const title = `Ajouter un persona fourni : ${offered.map((c) => nameOf(c.persona)).join(", ")}`
  return (
    <>
      {waiting.length > 0 && (
      <section aria-labelledby={id} className="flex flex-col gap-2 border-b bg-muted/40 px-4 py-3">
        <h2 id={id} className="m-0 flex items-center gap-2 font-medium"><ClockCountdownIcon aria-hidden className="size-4 shrink-0" />Changements en attente</h2>
        <ul className="m-0 flex list-none flex-col gap-2 p-0">
          {waiting.map((c) => (
            <li key={c.persona} data-change={c.state} className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
              <span className="min-w-0 flex-[1_1_16rem] [overflow-wrap:anywhere]"><span className="font-mono font-medium">{c.persona}</span> <span className={c.state === "failed" ? "text-destructive" : c.state === "unmatched" ? "text-warn" : undefined}>{changeText(c)}</span>
                {c.kept.length > 0 && <ul className="m-0 mt-1 flex list-disc flex-col gap-1 pl-5">{c.kept.map((k) => <KeptLine key={k.path} kept={k} />)}</ul>}
              </span>
              {c.state === "unmatched" && <Button size="sm" variant="outline" className="pointer-coarse:min-h-11" onClick={() => void dismiss(c)}>Garder {nameOf(c.persona)}</Button>}
              {c.kept.length > 0 && <Button size="sm" variant="outline" className="pointer-coarse:min-h-11" onClick={() => void dismiss(c)}>J’ai lu, pour {nameOf(c.persona)}</Button>}
              {c.state === "deleted" && <Button size="sm" variant="outline" className="pointer-coarse:min-h-11" onClick={() => void restore(c.persona)}><ArrowCounterClockwiseIcon aria-hidden />Rétablir {nameOf(c.persona)}</Button>}
            </li>
          ))}
        </ul>
        {error && <p role="alert" className="m-0 text-destructive">{error}</p>}
        {said}
      </section>
      )}
      {waiting.length === 0 && (said || error) && (
        <div className="border-b bg-muted/40 px-4 py-3">{said}{error && <p role="alert" className="m-0 text-destructive">{error}</p>}</div>
      )}
      {offered.length > 0 && (
        <details aria-label={title} className="more border-b px-4 py-1.5">
          <summary className="inline-flex min-h-7 items-center gap-1 rounded text-meta text-accent-text underline-offset-4 hover:underline pointer-coarse:min-h-11">{title}</summary>
          <ul className="m-0 flex max-w-2xl list-none flex-col gap-2 p-0 py-2">
            {offered.map((c) => (
              <li key={c.persona} data-change={c.state} className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
                <span className="min-w-0 flex-[1_1_16rem]"><b className="font-medium">{nameOf(c.persona)}</b> <span className="text-muted-foreground">{FOR[c.persona]}</span></span>
                <Button size="sm" variant="outline" className="pointer-coarse:min-h-11" onClick={() => void restore(c.persona, "ajouté")}>Ajouter {nameOf(c.persona)}</Button>
              </li>
            ))}
          </ul>
        </details>
      )}
    </>
  )
}
