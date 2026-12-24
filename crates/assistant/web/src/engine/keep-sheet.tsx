import { useEffect, useId, useState, type ReactNode } from "react"
import { WarningIcon, XIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select"
import { Sheet, SheetClose, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet"
import { Textarea } from "@/components/ui/textarea"
import { AnswerView } from "../display/display"
import { toolName, typo } from "../display/values"
import { Loading } from "../ui"
import { EngineError, getKeepOffer, keepAnswer, reasonOf, type AnswerRef, type KeepMode, type KeepOffer, type KeepPlace, type Rhythm } from "./api"
import { refreshKeptList } from "./kept"

/** What the owner already said when he asked for the box in words. */
export type Wishes = { name?: string; place?: KeepPlace; rhythm?: Rhythm }

const DAYS: [string, string][] = [["monday", "lundi"], ["tuesday", "mardi"], ["wednesday", "mercredi"], ["thursday", "jeudi"], ["friday", "vendredi"], ["saturday", "samedi"], ["sunday", "dimanche"]]

/**
 * « Garde ça »: the three ways to keep an answer, the one that fits already chosen by Bosco. Each says what it does,
 * and why when it is closed. A recomputed answer shows exactly what stays and what goes before he agrees: a sentence
 * that judged the figures of that day must not stand under new ones.
 */
export function KeepSheet({ source, wishes, onClose }: { source: AnswerRef; wishes: Wishes; onClose: () => void }) {
  const [offer, setOffer] = useState<KeepOffer | null | undefined>(undefined)
  const [error, setError] = useState<string | null>(null)
  const [attempt, setAttempt] = useState(0)
  const { persona, conversation, call } = source
  useEffect(() => {
    let live = true
    getKeepOffer({ persona, conversation, call }).then((o) => { if (live) setOffer(o) }, (e: unknown) => { if (live) { setOffer(null); setError(reasonOf(e)) } })
    return () => { live = false }
  }, [persona, conversation, call, attempt])
  const retry = () => { setError(null); setOffer(undefined); setAttempt((n) => n + 1) }
  return (
    <Sheet open onOpenChange={(open) => { if (!open) onClose() }}>
      <SheetContent side="right" showCloseButton={false} data-section="keep-sheet" className="w-[min(32rem,100vw)] gap-0 overflow-auto bg-background p-0 sm:max-w-[32rem]">
        <SheetHeader className="flex-row items-center justify-between border-b py-1 pr-1.5 pl-4">
          <SheetTitle className="font-semibold">Garder cette réponse</SheetTitle>
          <SheetClose render={<Button variant="ghost" size="icon" aria-label="Fermer" />}><XIcon aria-hidden /></SheetClose>
        </SheetHeader>
        <div className="p-4">
          {offer === undefined ? <Loading rows={3} label="Lecture de ce qui peut être gardé" />
            : offer === null ? error ? <div className="flex flex-col items-start gap-3"><p role="alert" className="m-0">{`Bosco n’a pas pu dire comment la garder : ${error}.`}</p><Button variant="outline" onClick={retry}>Réessayer</Button></div>
              : <p role="alert" className="m-0">Cette réponse n’est plus dans la conversation.</p>
              : <KeepForm source={source} offer={offer} wishes={wishes} onClose={onClose} />}
        </div>
      </SheetContent>
    </Sheet>
  )
}

function KeepForm({ source, offer, wishes, onClose }: { source: AnswerRef; offer: KeepOffer; wishes: Wishes; onClose: () => void }) {
  const id = useId()
  // An hour he named is a question to ask again; when that is closed, the way that fits stands and the reason shows.
  const [mode, setMode] = useState<KeepMode>(wishes.rhythm && offer.asked.possible ? "asked" : offer.best)
  // Until he writes one, the name follows the way: the title the model gave judged the figures of that day.
  const [written, setName] = useState(wishes.name)
  const name = written ?? (mode === "as_is" ? offer : offer[mode]).name
  const [place, setPlace] = useState<KeepPlace>(wishes.place ?? "today")
  const [question, setQuestion] = useState(offer.question)
  const [every, setEvery] = useState<Rhythm["every"] | "never">(wishes.rhythm?.every ?? "day")
  const [at, setAt] = useState(wishes.rhythm?.at ?? "07:00")
  const [day, setDay] = useState(wishes.rhythm?.day ?? "monday")
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const rhythm: Rhythm | undefined = every === "never" ? undefined : every === "hour" ? { every } : every === "day" ? { every, at } : { every, at, day }
  const ready = name.trim() !== "" && (mode !== "asked" || (question.trim() !== "" && (every === "never" || every === "hour" || at !== "")))
  const send = async () => {
    setBusy(true)
    setError(null)
    try {
      await keepAnswer({ source, name: name.trim(), place, mode, ...(mode === "asked" ? { question: question.trim(), ...(rhythm ? { rhythm } : {}) } : {}) })
      void refreshKeptList()
      onClose()
    } catch (e) {
      const why = e instanceof EngineError && e.fields.length ? e.fields.map((f) => f.message).join(" ; ") : reasonOf(e)
      setError(e instanceof EngineError && e.unknown ? "Pas de réponse claire : regardez sur Aujourd’hui si elle est gardée avant de recommencer." : `Pas gardée : ${why}`)
      setBusy(false)
    }
  }
  const reads = mode === "as_is" ? [] : offer[mode].reads
  return (
    <form className="flex flex-col gap-5" onSubmit={(e) => { e.preventDefault(); if (ready && !busy) void send() }}>
      <fieldset className="m-0 flex min-w-0 flex-col gap-2 border-0 p-0">
        <legend className="mb-1.5 p-0 font-semibold">Comment</legend>
        <Choice name={`${id}-mode`} on={mode === "as_is"} pick={() => setMode("as_is")} title="Telle quelle">Une copie datée. Elle ne changera plus.</Choice>
        <Choice name={`${id}-mode`} on={mode === "recomputed"} pick={() => setMode("recomputed")} title="Recalculée" closed={offer.recomputed.possible ? undefined : offer.recomputed.why ?? "Impossible pour cette réponse."}>
          Bosco refait ces lectures quand vous appuyez sur « Actualiser ». Aucun modèle : les chiffres seuls restent, sous les noms que leur donnent les données.
        </Choice>
        <Choice name={`${id}-mode`} on={mode === "asked"} pick={() => setMode("asked")} title="Redemandée" closed={offer.asked.possible ? undefined : offer.asked.why ?? "Impossible pour cette réponse."}>
          {`Bosco refait ces lectures, puis le modèle répond de nouveau à votre question : jusqu’à ${offer.model_calls} appels au modèle chaque fois.`}
        </Choice>
      </fieldset>

      {mode === "recomputed" && (
        <section aria-label="Ce qui change" className="flex flex-col gap-3">
          <div>
            <p className="m-0 font-semibold">Disparaît, parce que le modèle l’a écrit pour les chiffres de cette réponse</p>
            <ul className="m-0 mt-1 flex list-disc flex-col gap-0.5 pl-5 text-muted-foreground">{offer.gone.map((line, i) => <li key={i} className="[overflow-wrap:anywhere]">{line}</li>)}</ul>
          </div>
          {offer.preview && (
            <div className="flex flex-col gap-1.5">
              <p className="m-0 font-semibold">Reste</p>
              <div className="rounded-xl border bg-card p-3"><AnswerView answer={offer.preview} named="" /></div>
            </div>
          )}
        </section>
      )}

      {mode === "asked" && (
        <section aria-label="À redemander" className="flex flex-col gap-3">
          <Field><FieldLabel htmlFor={`${id}-q`}>La question</FieldLabel><Textarea id={`${id}-q`} value={question} maxLength={4000} rows={3} onChange={(e) => setQuestion(e.currentTarget.value)} /></Field>
          <div className="flex flex-wrap gap-3">
            <Field className="w-auto flex-[1_1_12rem]"><FieldLabel htmlFor={`${id}-every`}>Quand</FieldLabel>
              <NativeSelect id={`${id}-every`} className="w-full" value={every} onChange={(e) => setEvery(e.currentTarget.value as typeof every)}>
                <NativeSelectOption value="hour">Toutes les heures</NativeSelectOption>
                <NativeSelectOption value="day">Tous les jours</NativeSelectOption>
                <NativeSelectOption value="week">Toutes les semaines</NativeSelectOption>
                <NativeSelectOption value="never">Quand j’appuie seulement</NativeSelectOption>
              </NativeSelect>
            </Field>
            {every === "week" && <Field className="w-auto flex-[1_1_8rem]"><FieldLabel htmlFor={`${id}-day`}>Jour</FieldLabel>
              <NativeSelect id={`${id}-day`} className="w-full" value={day} onChange={(e) => setDay(e.currentTarget.value)}>{DAYS.map(([value, label]) => <NativeSelectOption key={value} value={value}>{label}</NativeSelectOption>)}</NativeSelect>
            </Field>}
            {(every === "day" || every === "week") && <Field className="w-auto flex-[0_1_7rem]"><FieldLabel htmlFor={`${id}-at`}>Heure</FieldLabel><Input id={`${id}-at`} type="time" value={at} onChange={(e) => setAt(e.currentTarget.value)} /></Field>}
          </div>
        </section>
      )}

      {reads.length > 0 && (
        <section aria-label="Ce qui sera relu">
          <p className="m-0 font-semibold">Relu à chaque fois</p>
          <ul className="m-0 mt-1 flex list-none flex-col gap-2 p-0">
            {reads.map((r, i) => (
              <li key={i} className="flex flex-col gap-0.5 text-muted-foreground [overflow-wrap:anywhere]">
                <span><span className="text-foreground">{toolName(r.tool)}</span>{r.arguments && ` · ${r.arguments}`}</span>
                {r.dated && <Note>Ses dates resteront les mêmes à chaque relecture.</Note>}
              </li>
            ))}
          </ul>
        </section>
      )}

      <Field><FieldLabel htmlFor={`${id}-name`}>Nom</FieldLabel><Input id={`${id}-name`} value={name} maxLength={120} onChange={(e) => setName(e.currentTarget.value)} /></Field>
      <fieldset className="m-0 flex min-w-0 flex-col gap-2 border-0 p-0">
        <legend className="mb-1.5 p-0 font-semibold">Où</legend>
        <div className="grid gap-2 sm:grid-cols-2">
          <Choice name={`${id}-place`} on={place === "today"} pick={() => setPlace("today")} title="Aujourd’hui" />
          <Choice name={`${id}-place`} on={place === "page"} pick={() => setPlace("page")} title="Une page à elle" />
        </div>
      </fieldset>
      {error && <p role="alert" className="m-0 text-destructive [overflow-wrap:anywhere]">{error}</p>}
      <div className="flex justify-end"><Button type="submit" disabled={!ready || busy} data-action="keep-confirm">{busy ? "Envoi…" : "Garder"}</Button></div>
    </form>
  )
}

const Note = ({ children }: { children: ReactNode }) => <span className="flex items-start gap-1.5 text-meta text-warn"><WarningIcon aria-hidden className="mt-0.5 size-3.5 shrink-0" />{children}</span>

/** One way or place, as a radio with what it means; closed, it says why. */
function Choice({ name, on, pick, title, closed, children }: { name: string; on: boolean; pick: () => void; title: string; closed?: string; children?: string }) {
  return (
    <label className={cn("flex min-w-0 items-start gap-2.5 rounded-lg border bg-card p-3 pointer-coarse:min-h-11", on && "border-primary bg-tint", closed && "bg-muted/40 text-muted-foreground")}>
      <input type="radio" name={name} checked={on} disabled={!!closed} onChange={pick} className="mt-1 size-4 shrink-0 accent-primary" />
      <span className="flex min-w-0 flex-col gap-0.5 [overflow-wrap:anywhere]">
        <span className="font-medium">{title}</span>
        {children && <span className="text-muted-foreground">{typo(children)}</span>}
        {closed && <span className="text-foreground">{typo(closed)}</span>}
      </span>
    </label>
  )
}
