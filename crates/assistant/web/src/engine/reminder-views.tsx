import { useState, type FormEvent } from "react"
import { AlarmIcon, ArrowRightIcon, BellRingingIcon, CheckIcon, StopCircleIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Field, FieldDescription, FieldError, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select"
import { Pill } from "../ui"
import { EngineError, ackNotice, cancelTimer, createTimer, reasonOf, type EngineNotice, type EngineTimer, type NewTimer, type Party } from "./api"
import { visible } from "../display/values"
import { nameOf } from "./persona"
import { refreshReminders, useReminders } from "./reminders"
import { ownerZone } from "./owner-zone"

/** An instant as the owner reads it: « 14:05 » today, « ven. 18 déc. à 14:05 » otherwise. */
export function atFr(iso: string | undefined, now = new Date()): string {
  if (!iso) return ""
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  const day = (x: Date) => x.toLocaleDateString("fr-FR", { timeZone: ownerZone() })
  const time = d.toLocaleTimeString("fr-FR", { timeZone: ownerZone(), hour: "2-digit", minute: "2-digit" })
  return day(d) === day(now) ? `à ${time}` : `le ${d.toLocaleDateString("fr-FR", { timeZone: ownerZone(), weekday: "short", day: "numeric", month: "short" })} à ${time}`
}

/** A wait in minutes as « 15 min », « 4 h », « 1 h 30 », « 2 j ». */
export function durationFr(minutes: number): string {
  if (minutes < 60) return `${minutes} min`
  if (minutes % 1440 === 0) return `${minutes / 1440} j`
  const h = Math.floor(minutes / 60), m = minutes % 60
  return m === 0 ? `${h} h` : `${h} h ${String(m).padStart(2, "0")}`
}

/** A period as a sentence start: « Toutes les 15 min », « Toutes les heures », « Tous les jours », « Tous les 2 jours ». */
export function everyFr(minutes: number): string {
  if (minutes === 60) return "Toutes les heures"
  if (minutes === 1440) return "Tous les jours"
  if (minutes % 1440 === 0) return `Tous les ${minutes / 1440} jours`
  return `Toutes les ${durationFr(minutes)}`
}

/** How far ahead an instant is: « dans 3 h 20 », « dans moins d’une minute », « en retard ». */
export function inFr(iso: string | undefined, now = Date.now()): string {
  if (!iso) return ""
  const left = Math.round((Date.parse(iso) - now) / 60_000)
  if (Number.isNaN(left)) return ""
  if (left < 0) return "à lire sous peu"
  if (left === 0) return "dans moins d’une minute"
  return `dans ${durationFr(left)}`
}

/** Who set it, in a sentence. */
const byFr = (p: Party) => (p.kind === "owner" ? "vous" : p.kind === "persona" && p.id ? nameOf(p.id) : p.id ?? p.kind)

/** The conversation a persona's reminder came from, when it says which. */
export const originHref = (x: { created_by: Party; conversation?: string }) =>
  x.created_by.kind === "persona" && x.created_by.id && x.conversation
    ? `#conversation/${encodeURIComponent(x.created_by.id)}/${encodeURIComponent(x.conversation)}` : null

const say = (e: unknown) => reasonOf(e)

/** Marks one notice read; the timer is left as it is. */
async function ack(n: EngineNotice): Promise<string | null> {
  try { await ackNotice(n.id); return null } catch (e) {
    return e instanceof EngineError && e.status === 404 ? "Ce rappel n’existe plus." : `Non marqué comme lu : ${say(e)}.`
  } finally { void refreshReminders() }
}

/** Stops one timer; its notice, if any, stays unread. */
async function stop(t: { id: string }): Promise<string | null> {
  try { await cancelTimer(t.id); return null } catch (e) {
    return e instanceof EngineError && e.code === "timer_not_active" ? "Ce rappel était déjà terminé ou arrêté." : `Non arrêté : ${say(e)}.`
  } finally { void refreshReminders() }
}

/**
 * One unread notice: what was due and when, who set it and from which conversation, how many firings it stands for.
 * « Lu » marks this notice read; « Arrêter » stops a repeating timer. They are separate: reading one firing never stops
 * the next, stopping the timer never hides what already fired.
 */
export function NoticeCard(props: { notice: EngineNotice; compact?: boolean; showOrigin?: boolean }) {
  return props.notice.extension ? <MessageCard notice={props.notice} from={props.notice.extension} /> : <TimerNotice {...props} />
}

/** What an extension tells him: Bosco says from where, the rest is the extension's own text, quoted and drawn as text. */
function MessageCard({ notice, from }: { notice: EngineNotice; from: { id: string; title: string } }) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  return (
    <article data-notice-id={notice.id} aria-label={`Message de l’extension ${visible(from.title)}`} className="flex flex-col gap-2 rounded-xl border border-warn/40 bg-card p-4">
      <p className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">
        Message de l’extension « {visible(from.title)} », {atFr(notice.fired_at)}
        {notice.occurrences > 1 && <span className="font-medium text-warn"> · {notice.occurrences - 1} plus ancien{notice.occurrences > 2 ? "s" : ""} non lu{notice.occurrences > 2 ? "s" : ""}, remplacé{notice.occurrences > 2 ? "s" : ""}</span>}
      </p>
      <blockquote className="m-0 flex flex-col gap-1 border-l-2 pl-3 [overflow-wrap:anywhere]">
        <b className="font-semibold">{visible(notice.label)}</b>
        <span className="whitespace-pre-wrap">{visible(notice.text ?? "")}</span>
      </blockquote>
      <div className="flex flex-wrap items-center gap-3">
        <Button size="sm" disabled={busy} data-action="notice-ack" aria-label={`Marquer comme lu : ${visible(notice.label)}`} onClick={() => { setBusy(true); void ack(notice).then((e) => { setError(e); setBusy(false) }) }}><CheckIcon aria-hidden />Lu</Button>
        <a href={`#page/${encodeURIComponent(from.id)}/`} className="text-meta text-info no-underline hover:underline">ouvrir sa page</a>
      </div>
      {error && <p role="alert" className="m-0 text-meta text-destructive">{error}</p>}
    </article>
  )
}

function TimerNotice({ notice, compact, showOrigin = true }: { notice: EngineNotice; compact?: boolean; showOrigin?: boolean }) {
  const { timers } = useReminders()
  const live = timers.find((t) => t.id === notice.timer_id && t.state === "active")
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const href = originHref(notice)
  const run = (f: () => Promise<string | null>) => { setBusy(true); void f().then((e) => { setError(e); setBusy(false) }) }
  return (
    <article data-notice-id={notice.id} aria-labelledby={`notice-${notice.id}`}
      className={cn("flex flex-col gap-2 rounded-xl border border-warn/40 bg-card", compact ? "p-2.5 text-meta" : "p-4")}>
      <div className="flex flex-wrap items-center gap-2 text-meta text-muted-foreground">
        <Pill tone="warn" icon={<BellRingingIcon aria-hidden className="size-3.5" />}>Rappel</Pill>
        <span>{notice.due_at ? `prévu ${atFr(notice.due_at)}` : ""}</span>
        {notice.occurrences > 1 && <span className="font-medium text-warn">· revenu {notice.occurrences} fois sans être lu</span>}
      </div>
      <h3 id={`notice-${notice.id}`} className={cn("m-0 font-semibold [overflow-wrap:anywhere]", !compact && "text-lead")}>{notice.label}</h3>
      {showOrigin && (
        <p className="m-0 text-meta text-muted-foreground">
          Posé par {byFr(notice.created_by)}
          {href && <> · <a href={href} data-action="notice-origin" className="inline-flex items-center gap-1 text-info no-underline hover:underline">ouvrir la conversation<ArrowRightIcon aria-hidden className="size-3" /></a></>}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <Button size="sm" disabled={busy} data-action="notice-ack" aria-label={`Marquer comme lu : ${notice.label}`} onClick={() => run(() => ack(notice))}><CheckIcon aria-hidden />Lu</Button>
        {live && (
          <Button size="sm" variant="ghost" disabled={busy} data-action="timer-cancel" data-timer-id={live.id} aria-label={`Arrêter le rappel : ${live.label}`} onClick={() => run(() => stop(live))}>
            <StopCircleIcon aria-hidden />Arrêter {live.kind === "every" ? "les prochains" : "le rappel"}
          </Button>
        )}
      </div>
      {error && <p role="alert" className="m-0 text-meta text-destructive">{error}</p>}
    </article>
  )
}

/** One active timer as a line: when it fires next, how often, who set it, and Arrêter. */
export function TimerLine({ timer, showOrigin = true }: { timer: EngineTimer; showOrigin?: boolean }) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const href = originHref(timer)
  return (
    <li data-timer-id={timer.id} className="flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2.5">
      <AlarmIcon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      <span className="flex min-w-0 flex-[1_1_14rem] flex-col gap-0.5">
        <span className="font-medium [overflow-wrap:anywhere]">{timer.label}</span>
        <span className="text-meta text-muted-foreground">
          {timer.kind === "every" && timer.every_minutes ? `${everyFr(timer.every_minutes)} · ` : "Une fois · "}
          {timer.next_due_at ? `${inFr(timer.next_due_at)} (${atFr(timer.next_due_at)})` : "terminé"}
          {showOrigin && <>{" · posé par "}{byFr(timer.created_by)}</>}
          {showOrigin && href && <> · <a href={href} className="text-info no-underline hover:underline">sa conversation</a></>}
        </span>
        {error && <span role="alert" className="text-meta text-destructive">{error}</span>}
      </span>
      <Button size="sm" variant="ghost" disabled={busy} data-action="timer-cancel" data-timer-id={timer.id} aria-label={`Arrêter le rappel : ${timer.label}`}
        onClick={() => { setBusy(true); void stop(timer).then((e) => { setError(e); setBusy(false) }) }}>
        <StopCircleIcon aria-hidden />Arrêter
      </Button>
    </li>
  )
}

/** The largest wait the server takes, in minutes: one year. */
export const MAX_MINUTES = 527_040

export type Mode = "in" | "every" | "at"
export type Unit = "min" | "h"
/** When something fires: once in some time, every some time, or once at a date and time. */
export type Timing = { in_minutes?: number; at?: string; every_minutes?: number }

/** Minutes from an amount and its unit; null unless a whole number of minutes from 1 to a year. */
export function toMinutes(amount: string, unit: Unit): number | null {
  if (!/^\d+(?:[.,]\d+)?$/.test(amount.trim())) return null
  const n = Number(amount.trim().replace(",", "."))
  const minutes = unit === "h" ? n * 60 : n
  return Number.isInteger(minutes) && minutes >= 1 && minutes <= MAX_MINUTES ? minutes : null
}

/** The timing for a form's values, or the French reason it cannot be sent; reminders and missions share it. */
export function timingOf(mode: Mode, amount: string, unit: Unit, at: string): Timing | string {
  if (mode === "at") {
    const when = new Date(at)
    if (!at || Number.isNaN(when.getTime())) return "Choisissez une date et une heure."
    if (when.getTime() <= Date.now()) return "Cette date est passée."
    return { at: when.toISOString() }
  }
  const minutes = toMinutes(amount, unit)
  if (minutes === null) return "Une durée entière en minutes, d’une minute à un an (par exemple 15 min ou 4 h)."
  return mode === "every" ? { every_minutes: minutes } : { in_minutes: minutes }
}

/** The request for a form's values, or the French reason it cannot be sent. */
export function timerRequest(label: string, mode: Mode, amount: string, unit: Unit, at: string): NewTimer | string {
  const text = label.trim()
  if (!text) return "Donnez un libellé au rappel."
  const timing = timingOf(mode, amount, unit, at)
  return typeof timing === "string" ? timing : { label: text, ...timing }
}

/**
 * The « Quand » controls' values. `exactAt` is an instant as it was given (RFC 3339 with its offset, seconds kept),
 * sent as is until the owner edits the date. `first`, for a repetition only, is a first firing apart from the
 * period: in some time or at a date, then every period.
 */
export type TimingValue = { mode: Mode; amount: string; unit: Unit; at: string; exactAt?: string; first?: FirstFiring }
export type FirstFiring = { mode: "in" | "at"; amount: string; unit: Unit; at: string; exactAt?: string }

/** An RFC 3339 instant with its offset, as the server reads one. */
export const RFC3339 = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/i

/** An instant as a datetime-local field shows it, in this browser's zone, seconds kept when there are any. */
export function localInput(iso: string): string {
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return ""
  const p = (n: number) => String(n).padStart(2, "0")
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}${d.getSeconds() ? `:${p(d.getSeconds())}` : ""}`
}

/** Minutes as the amount and unit fields show them: whole hours in hours, anything else in minutes. */
export const amountOf = (minutes: number): { amount: string; unit: Unit } =>
  minutes % 60 === 0 ? { amount: String(minutes / 60), unit: "h" } : { amount: String(minutes), unit: "min" }

function instantOf(at: string, exactAt: string | undefined): { at: string } | string {
  if (exactAt) {
    const t = Date.parse(exactAt)
    if (!RFC3339.test(exactAt) || Number.isNaN(t)) return "Choisissez une date et une heure."
    return t <= Date.now() ? "Cette date est passée." : { at: exactAt }
  }
  const when = new Date(at)
  if (!at || Number.isNaN(when.getTime())) return "Choisissez une date et une heure."
  if (when.getTime() <= Date.now()) return "Cette date est passée."
  return { at: when.toISOString() }
}

/** The timing for the « Quand » values, the exact instant and a separate first firing included, or why not. */
export function timingOfValue(v: TimingValue): Timing | string {
  if (v.mode === "at") return instantOf(v.at, v.exactAt)
  const minutes = toMinutes(v.amount, v.unit)
  if (minutes === null) return "Une durée entière en minutes, d’une minute à un an (par exemple 15 min ou 4 h)."
  if (v.mode === "in") return { in_minutes: minutes }
  if (!v.first) return { every_minutes: minutes }
  if (v.first.mode === "at") {
    const first = instantOf(v.first.at, v.first.exactAt)
    return typeof first === "string" ? `Premier tour : ${first.charAt(0).toLowerCase()}${first.slice(1)}` : { ...first, every_minutes: minutes }
  }
  const delay = toMinutes(v.first.amount, v.first.unit)
  return delay === null ? "Premier tour : une durée entière en minutes, d’une minute à un an." : { in_minutes: delay, every_minutes: minutes }
}

/** The « Quand » controls: once in some time, every some time, or once at a date; `idPrefix` keeps two forms apart. */
export function TimingFields({ idPrefix, value, onChange, allowFirst }: { idPrefix: string; value: TimingValue; onChange: (v: TimingValue) => void; allowFirst?: boolean }) {
  const { mode, amount, unit, at } = value
  const set = (patch: Partial<TimingValue>) => onChange({ ...value, ...patch })
  const first = value.first
  const setFirst = (patch: Partial<FirstFiring>) => set({ first: { mode: "in", amount: "1", unit: "h", at: "", ...first, ...patch } })
  return (
    <>
      <Field>
        <FieldLabel htmlFor={`${idPrefix}-mode`}>Quand</FieldLabel>
        <NativeSelect id={`${idPrefix}-mode`} className="w-full" value={mode} onChange={(e) => set({ mode: e.currentTarget.value as Mode })}>
          <NativeSelectOption value="in">Une fois, dans…</NativeSelectOption>
          <NativeSelectOption value="every">Toutes les…</NativeSelectOption>
          <NativeSelectOption value="at">Une fois, le…</NativeSelectOption>
        </NativeSelect>
      </Field>
      {mode === "at" ? (
        <Field>
          <FieldLabel htmlFor={`${idPrefix}-at`}>Date et heure</FieldLabel>
          <Input id={`${idPrefix}-at`} type="datetime-local" step={value.exactAt ? 1 : undefined} value={at} onChange={(e) => set({ at: e.currentTarget.value, exactAt: undefined })} />
          {value.exactAt && <ExactInstant id={`${idPrefix}-at-exact`} iso={value.exactAt} />}
        </Field>
      ) : (
        <div className="flex items-end gap-2">
          <Field className="w-24">
            <FieldLabel htmlFor={`${idPrefix}-amount`}>Durée</FieldLabel>
            <Input id={`${idPrefix}-amount`} inputMode="decimal" value={amount} onChange={(e) => set({ amount: e.currentTarget.value })} />
          </Field>
          <NativeSelect aria-label="Unité" value={unit} onChange={(e) => set({ unit: e.currentTarget.value as Unit })}>
            <NativeSelectOption value="min">minutes</NativeSelectOption>
            <NativeSelectOption value="h">heures</NativeSelectOption>
          </NativeSelect>
        </div>
      )}
      {allowFirst && mode === "every" && (
        <div className="col-span-full flex flex-wrap items-end gap-3" data-section={`${idPrefix}-first`}>
          <Field className="w-auto min-w-[12rem]">
            <FieldLabel htmlFor={`${idPrefix}-first`}>Premier tour</FieldLabel>
            <NativeSelect id={`${idPrefix}-first`} className="w-full" value={first?.mode ?? "period"}
              onChange={(e) => { const v = e.currentTarget.value; if (v === "period") set({ first: undefined }); else setFirst({ mode: v as "in" | "at" }) }}>
              <NativeSelectOption value="period">Après une période</NativeSelectOption>
              <NativeSelectOption value="in">Dans…</NativeSelectOption>
              <NativeSelectOption value="at">Le…</NativeSelectOption>
            </NativeSelect>
          </Field>
          {first?.mode === "at" && (
            <Field className="w-auto">
              <FieldLabel htmlFor={`${idPrefix}-first-at`}>Date et heure du premier tour</FieldLabel>
              <Input id={`${idPrefix}-first-at`} type="datetime-local" step={first.exactAt ? 1 : undefined} value={first.at} onChange={(e) => setFirst({ at: e.currentTarget.value, exactAt: undefined })} />
              {first.exactAt && <ExactInstant id={`${idPrefix}-first-at-exact`} iso={first.exactAt} />}
            </Field>
          )}
          {first?.mode === "in" && (
            <div className="flex items-end gap-2">
              <Field className="w-24">
                <FieldLabel htmlFor={`${idPrefix}-first-amount`}>Dans</FieldLabel>
                <Input id={`${idPrefix}-first-amount`} inputMode="decimal" value={first.amount} onChange={(e) => setFirst({ amount: e.currentTarget.value })} />
              </Field>
              <NativeSelect aria-label="Unité du premier tour" value={first.unit} onChange={(e) => setFirst({ unit: e.currentTarget.value as Unit })}>
                <NativeSelectOption value="min">minutes</NativeSelectOption>
                <NativeSelectOption value="h">heures</NativeSelectOption>
              </NativeSelect>
            </div>
          )}
        </div>
      )}
    </>
  )
}

/** The instant a field was filled with, as given: sent unchanged until the owner edits the date. */
function ExactInstant({ id, iso }: { id: string; iso: string }) {
  return (
    <FieldDescription id={id} data-section="timing-exact">
      Instant exact proposé : <span className="font-mono [overflow-wrap:anywhere]">{iso}</span> ({atFr(iso)}, heure de Paris). Envoyé tel quel tant que vous ne changez pas la date.
    </FieldDescription>
  )
}

/** Setting a reminder: a label, and once in some time, every some time, or at a date and time. */
export function TimerForm({ onSignedOut }: { onSignedOut: () => void }) {
  const [label, setLabel] = useState("")
  const [timing, setTiming] = useState<TimingValue>({ mode: "in", amount: "4", unit: "h", at: "" })
  const { mode, amount, unit, at } = timing
  const [error, setError] = useState<string | null>(null)
  const [done, setDone] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const submit = async (e: FormEvent) => {
    e.preventDefault()
    setDone(null)
    const request = timerRequest(label, mode, amount, unit, at)
    if (typeof request === "string") { setError(request); return }
    setError(null)
    setBusy(true)
    try {
      const created = await createTimer(request)
      setLabel("")
      setDone(`Rappel posé : « ${created.label} », ${created.kind === "every" && created.every_minutes ? `${everyFr(created.every_minutes).toLowerCase()}, ` : ""}prochain ${atFr(created.next_due_at)}.`)
    } catch (err) {
      if (err instanceof EngineError && err.status === 401) { onSignedOut(); return }
      setError(err instanceof EngineError && err.code === "invalid"
        ? `Refusé : ${err.fields.map((f) => f.message).join(" ; ") || "valeurs invalides"}.`
        : err instanceof EngineError && err.unknown ? "Résultat inconnu : le rappel a peut-être été posé. Regardez la liste avant de recommencer."
          : `Non posé : ${say(err)}.`)
    } finally {
      setBusy(false)
      void refreshReminders()
    }
  }
  return (
    <form aria-label="Nouveau rappel" className="flex flex-col gap-3 border-t px-3 py-3" onSubmit={(e) => void submit(e)}>
      <div className="grid gap-3 @min-[44rem]:grid-cols-[minmax(0,1fr)_auto_auto] @min-[44rem]:items-end">
        <Field>
          <FieldLabel htmlFor="r-label">Rappel</FieldLabel>
          <Input id="r-label" maxLength={200} value={label} placeholder="Relancer le plombier" onChange={(e) => setLabel(e.currentTarget.value)} />
        </Field>
        <TimingFields idPrefix="r" value={timing} onChange={setTiming} />
      </div>
      <FieldDescription>
        {mode === "every" ? "Le premier rappel vient après une période, puis à chaque période jusqu’à ce que vous l’arrêtiez." : "Un rappel vous prévient ici, rien d’autre : il ne lance aucun travail et ne réveille aucun persona."}
        {" "}Il s’affiche dans Aujourd’hui quand une page de Bosco est ouverte ; rien n’est envoyé quand elle est fermée.
      </FieldDescription>
      {error && <FieldError role="alert">{error}</FieldError>}
      {done && <p role="status" className="m-0 text-meta text-accent-text">{done}</p>}
      <Button type="submit" size="sm" className="self-start" disabled={busy} data-action="timer-create">{busy ? "Envoi…" : "Poser le rappel"}</Button>
    </form>
  )
}

/** Travail's reminders: every active timer and the form to set one. */
export function TimersPanel({ onSignedOut }: { onSignedOut: () => void }) {
  const { timers, error, at } = useReminders()
  const active = timers.filter((t) => t.state === "active")
  const [open, setOpen] = useState(false)
  return (
    <section aria-labelledby="r-title" data-section="reminders" className="overflow-hidden rounded-xl border bg-card">
      <div className="flex flex-wrap items-center gap-2 px-3 py-2.5">
        <AlarmIcon aria-hidden className="size-4 text-muted-foreground" />
        <h2 id="r-title" className="m-0 font-semibold">Rappels</h2>
        <span className="num text-meta text-muted-foreground">{active.length} actif{active.length > 1 ? "s" : ""}</span>
        <Button size="sm" variant={open ? "ghost" : "outline"} className="ml-auto" aria-expanded={open} data-action="timer-add" onClick={() => setOpen((v) => !v)}>
          {open ? "Fermer" : "Nouveau rappel"}
        </Button>
      </div>
      {error && <p role="status" className="m-0 border-t px-3 py-2 text-meta text-destructive">Rappels non relus : {error}.{at ? " La liste montre la dernière lecture." : ""}</p>}
      {active.length === 0 ? (
        !open && <p className="m-0 border-t px-3 py-2.5 text-meta text-muted-foreground">Aucun rappel en cours. Un rappel vous prévient dans Aujourd’hui au moment voulu, une fois ou à intervalle régulier.</p>
      ) : (
        <ul aria-label="Rappels actifs" className="m-0 list-none divide-y border-t p-0">{active.map((t) => <TimerLine key={t.id} timer={t} />)}</ul>
      )}
      {open && <TimerForm onSignedOut={onSignedOut} />}
    </section>
  )
}
