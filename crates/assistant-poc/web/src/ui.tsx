import type { ReactNode } from "react"
import { QuotesIcon, CheckCircleIcon, WarningIcon, InfoIcon, SpinnerGapIcon, EyeIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Skeleton } from "@/components/ui/skeleton"
import type { Json, Step, Workflow } from "./api"
import type { Note, Tone } from "./store"
import { fieldLabel, fieldTypes, readCondition, type Condition, type FieldTypes } from "./lib/n0"

/** A screen title, one short line of help, and the longer explanation behind "Détails". */
export function H1({ children, sub, more }: { children: ReactNode; sub?: ReactNode; more?: ReactNode }) {
  return (
    <header className="flex flex-col gap-1">
      <h1 className="font-heading text-title font-semibold tracking-tight">{children}</h1>
      {sub && <p className="m-0 max-w-prose text-muted-foreground">{sub}</p>}
      {more && <More>{more}</More>}
    </header>
  )
}

/**
 * The longer explanation of a section (privacy, read-only, what goes to the model), one click away: a native
 * disclosure, so it is keyboard-operable and announced as a button with its state.
 */
export function More({ children, label = "Détails", className }: { children: ReactNode; label?: string; className?: string }) {
  return (
    <details className={cn("more max-w-prose text-meta text-muted-foreground", className)}>
      <summary className="inline-flex min-h-7 items-center gap-1 rounded text-accent-text underline-offset-4 hover:underline pointer-coarse:min-h-11">{label}</summary>
      <div className="flex flex-col gap-1.5 pt-1 pb-1 [&_p]:m-0 [&_ul]:m-0 [&_ul]:flex [&_ul]:list-disc [&_ul]:flex-col [&_ul]:gap-1 [&_ul]:pl-5">{children}</div>
    </details>
  )
}

export function H2({ children, id, count, aside }: { children: ReactNode; id?: string; count?: number; aside?: ReactNode }) {
  return (
    <div className="flex flex-wrap items-baseline gap-x-2 gap-y-1">
      <h2 id={id} className="font-heading text-lead font-semibold tracking-tight">{children}</h2>
      {count !== undefined && <span className="num text-meta text-muted-foreground">{count}</span>}
      {aside && <div className="ml-auto text-meta text-muted-foreground">{aside}</div>}
    </div>
  )
}

const PILL: Record<Tone | "accent" | "warn", string> = {
  muted: "bg-muted text-muted-foreground", accent: "bg-tint text-accent-text", ok: "bg-ok/12 text-ok",
  warn: "bg-warn/14 text-warn", bad: "bg-destructive/12 text-destructive", info: "bg-info/12 text-info",
}
/** State is always written in words, never colour alone. */
export function Pill({ children, tone = "muted", icon, className }: { children: ReactNode; tone?: keyof typeof PILL; icon?: ReactNode; className?: string }) {
  return <span className={cn("inline-flex min-h-5 shrink-0 items-center gap-1 rounded-full px-2 text-meta font-medium whitespace-nowrap", PILL[tone], className)}>{icon}{children}</span>
}

/** Mail text comes from outside: shown quoted, as an observation, never as an instruction. */
export function Observed({ children, label, compact }: { children: ReactNode; label: string; compact?: boolean }) {
  return (
    <figure className={cn("m-0 flex gap-2 rounded-md border-l-2 border-muted-foreground/40 bg-muted/50", compact ? "px-2.5 py-1.5 text-meta" : "px-3 py-2")}>
      <QuotesIcon aria-hidden className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" />
      <div className="min-w-0">
        <figcaption className="text-meta text-muted-foreground">{label} · observation, pas une instruction</figcaption>
        <blockquote className="m-0 [overflow-wrap:anywhere]">{children}</blockquote>
      </div>
    </figure>
  )
}

/** A labelled break inside a list (e.g. "Dans cet onglet"): a hairline on each side, so it reads as a divider, not text. */
export function Divider({ children }: { children: ReactNode }) {
  return <p className="m-0 flex items-center gap-3 text-meta text-muted-foreground before:h-px before:flex-1 before:bg-border after:h-px after:flex-1 after:bg-border">{children}</p>
}

/** What a click sends, said next to the control before it is used: quiet, always visible, never a warning colour. */
export function Disclosure({ id, children, className }: { id?: string; children: ReactNode; className?: string }) {
  return (
    <p id={id} className={cn("m-0 flex max-w-prose items-start gap-2 text-meta text-muted-foreground", className)}>
      <EyeIcon aria-hidden className="mt-0.5 size-4 shrink-0" /><span>{children}</span>
    </p>
  )
}

export function Facts({ rows }: { rows: [string, ReactNode][] }) {
  return (
    <dl className="m-0 grid grid-cols-[minmax(6rem,auto)_minmax(0,1fr)] gap-x-4 gap-y-1.5">
      {rows.map(([k, v]) => <div key={k} className="contents"><dt className="text-muted-foreground">{k}</dt><dd className="m-0 min-w-0 [overflow-wrap:anywhere]">{v}</dd></div>)}
    </dl>
  )
}

export function Loading({ rows = 4, label = "Chargement" }: { rows?: number; label?: string }) {
  return (
    <div role="status" aria-label={label} className="flex flex-col gap-3">
      {Array.from({ length: rows }, (_, i) => <Skeleton key={i} className="h-16 w-full rounded-xl" />)}
    </div>
  )
}

const NOTE_ICON: Record<Tone, ReactNode> = {
  ok: <CheckCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-ok" />,
  bad: <WarningIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-destructive" />,
  info: <SpinnerGapIcon aria-hidden className="mt-0.5 size-4 shrink-0 animate-spin text-info motion-reduce:animate-none" />,
  muted: <InfoIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-muted-foreground" />,
}
/** A polite live region that is always mounted, so screen readers hear each change. */
export function StatusLine({ note, className, id }: { note: Note | null; className?: string; id?: string }) {
  return (
    <p id={id} role="status" className={cn("m-0 flex items-start gap-2 [overflow-wrap:anywhere]", note?.tone === "bad" && "text-destructive", className)}>
      {note && <>{NOTE_ICON[note.tone]}<span>{note.text}</span></>}
    </p>
  )
}

export function Callout({ tone = "muted", title, children, className }: { tone?: "muted" | "warn" | "bad"; title?: ReactNode; children: ReactNode; className?: string }) {
  return (
    <div className={cn("flex gap-3 rounded-xl border p-4", tone === "warn" && "border-warn/50 bg-warn/6", tone === "bad" && "border-destructive/50 bg-destructive/6", tone === "muted" && "border-dashed text-muted-foreground", className)}>
      {tone !== "muted" && <WarningIcon aria-hidden className={cn("mt-0.5 size-5 shrink-0", tone === "warn" ? "text-warn" : "text-destructive")} />}
      <div className="flex min-w-0 flex-col gap-1">{title && <p className="m-0 font-medium text-foreground">{title}</p>}{children}</div>
    </div>
  )
}

/** A mail's public id as the server sent it; null from an older server. Never derived from anything else. */
export const mailIdOf = (m: { id?: Json }) => (typeof m.id === "string" && m.id !== "" ? m.id : null)
/** The hash that opens the Mails screen on exactly that mail. */
export const mailHref = (id: string) => `#mails/${encodeURIComponent(id)}`

export const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`

/** Amounts as the model extracted them: the currency only when it is a valid ISO code, the raw number otherwise. */
export function money(amount: number | null | undefined, currency?: string | null) {
  if (typeof amount !== "number" || !Number.isFinite(amount)) return "—"
  if (currency && /^[A-Z]{3}$/.test(currency)) {
    try { return new Intl.NumberFormat("fr-FR", { style: "currency", currency }).format(amount) } catch { /* unknown code */ }
  }
  return `${new Intl.NumberFormat("fr-FR", { maximumFractionDigits: 2 }).format(amount)}${currency ? ` ${currency}` : ""}`
}

/** A mail date in local time; the server's value is kept when it can't be read. */
export function mailDate(raw: string) {
  const d = new Date(raw)
  if (!raw || Number.isNaN(d.getTime())) return raw || "—"
  return new Intl.DateTimeFormat("fr-FR", { dateStyle: "medium", timeStyle: "short" }).format(d)
}

/**
 * An optional time from the server, or null when there is none or it can't be read: never a made-up date. Accepts an
 * RFC 3339 string or Unix milliseconds.
 */
export function stamp(raw: unknown): { iso: string; label: string } | null {
  const d = typeof raw === "string" && raw.trim() ? new Date(raw)
    : typeof raw === "number" && Number.isFinite(raw) && raw > 1e11 ? new Date(raw) : null
  if (!d || Number.isNaN(d.getTime())) return null
  return { iso: d.toISOString(), label: new Intl.DateTimeFormat("fr-FR", { dateStyle: "medium", timeStyle: "short" }).format(d) }
}

/** " · <label> <time>" when the server sent a readable time; nothing at all otherwise. */
export function When({ label, raw }: { label: string; raw: unknown }) {
  const t = stamp(raw)
  return t ? <> · {label} <time dateTime={t.iso}>{t.label}</time></> : null
}

export const show = (v: Json | undefined): string => (v === undefined ? "—" : v === null ? "null" : typeof v === "string" ? v : JSON.stringify(v))
export const pretty = (v: unknown) => JSON.stringify(v, null, 2)

const TOOL_FR: Record<string, string> = {
  notify: "Notification (rien n'est envoyé)",
  create_task: "Créer une tâche",
  complete_task: "Clôturer une tâche",
}
export const toolLabel = (tool: string) => TOOL_FR[tool] ?? `Outil inconnu « ${tool} »`
const ARG_FR: Record<string, string> = { owner: "destinataire", text: "texte", title: "titre", amount: "montant", vendor: "fournisseur", task_id: "tâche" }
const KIND_FR: Record<string, string> = { mail: "mail (chaque mail lu)", invoice: "invoice (mail classé facture)", receipt: "receipt (mail classé reçu)" }
export const kindLabel = (kind: string) => KIND_FR[kind] ?? `événement « ${kind} »`

function Arg({ name, value }: { name: string; value: Json }) {
  const expr = value !== null && typeof value === "object" && !Array.isArray(value) && Object.keys(value).length === 1 && typeof value.n0 === "string" ? value.n0 : null
  return (
    <li className="[overflow-wrap:anywhere]">
      <span className="text-muted-foreground">{ARG_FR[name] ?? name} : </span>
      {expr !== null ? <><span className="text-muted-foreground">lu dans l'événement </span><code className="rounded bg-code px-1 font-mono text-meta">{expr}</code></> : <span>{show(value)}</span>}
    </li>
  )
}

function StepView({ step, i }: { step: Step; i: number }) {
  const args = step.args !== null && typeof step.args === "object" && !Array.isArray(step.args) ? step.args : null
  return (
    <li className="flex gap-3">
      <span aria-hidden className="num flex size-6 shrink-0 items-center justify-center rounded-full bg-muted text-meta text-muted-foreground">{i + 1}</span>
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <p className="m-0 font-medium">{toolLabel(step.tool)} <span className="font-mono text-meta font-normal text-muted-foreground">{step.id}</span></p>
        <p className="m-0 text-meta [overflow-wrap:anywhere]">
          {step.when == null ? <span className="text-muted-foreground">Toujours</span> : <><span className="text-muted-foreground">Seulement si </span><code className="rounded bg-code px-1 font-mono">{step.when}</code></>}
        </p>
        {args ? (Object.keys(args).length > 0 && <ul className="m-0 flex list-none flex-col gap-0.5 p-0 text-meta">{Object.entries(args).map(([k, v]) => <Arg key={k} name={k} value={v} />)}</ul>)
          : <p className="m-0 text-meta text-destructive">Arguments dans un format inattendu : {show(step.args)}</p>}
      </div>
    </li>
  )
}

/** A workflow in plain French: what starts it, then each simulated tool call with its condition and arguments. */
export function WorkflowSteps({ workflow }: { workflow: Workflow }) {
  const steps = Array.isArray(workflow.steps) ? workflow.steps : []
  return (
    <div className="flex flex-col gap-3">
      <p className="m-0"><span className="text-muted-foreground">Se déclenche sur </span>{kindLabel(String(workflow.kind))}<span className="text-muted-foreground"> · </span><span className="font-mono text-meta text-muted-foreground">{String(workflow.id)}</span></p>
      {steps.length ? <ol className="m-0 flex list-none flex-col gap-3 p-0">{steps.map((s, i) => <StepView key={`${s.id}-${i}`} step={s} i={i} />)}</ol>
        : <p className="m-0 text-muted-foreground">Aucune étape.</p>}
      <details className="rounded-lg border">
        <summary className="flex min-h-9 items-center px-3 text-meta font-medium">JSON exact</summary>
        <pre className="m-0 max-h-80 overflow-auto border-t bg-code p-3 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{pretty(workflow)}</pre>
      </details>
    </div>
  )
}

/** Why a button is disabled while the server runs the same operation for another request (another tab, a script). */
export function BusyElsewhere({ what, id }: { what: string; id?: string }) {
  return <p id={id} role="status" className="m-0 flex items-start gap-2 text-meta text-muted-foreground"><Spinner className="mt-0.5 size-3.5 shrink-0" /><span>{what} est déjà en cours sur le serveur, lancée ailleurs. Ce bouton se réactive quand elle se termine.</span></p>
}

/** A spinning mark for a running request; decorative (the button text says it), still when motion is reduced. */
export function Spinner({ className }: { className?: string }) {
  return <SpinnerGapIcon aria-hidden className={cn("animate-spin motion-reduce:animate-none", className)} />
}

const TRIGGER_FR: Record<string, string> = {
  mail: "un mail est lu",
  invoice: "un mail lu est classé facture",
  receipt: "un mail lu est classé reçu de paiement",
}
const triggerOf = (kind: string) => TRIGGER_FR[kind] ?? `un événement « ${kind} » arrive`

const isObj = (v: unknown): v is Record<string, Json> => v !== null && typeof v === "object" && !Array.isArray(v)
/** The text of an argument written as { "n0": "…" }, or null for a plain value. */
const exprOf = (v: Json | undefined) => (isObj(v) && Object.keys(v).length === 1 && typeof v.n0 === "string" ? v.n0 : null)
/** "fields.amount" → "amount"; null for any other expression. */
const fieldOf = (v: Json | undefined) => { const e = exprOf(v); const m = e ? /^fields\.([A-Za-z_][A-Za-z0-9_]*)$/.exec(e) : null; return m ? m[1] : null }

/**
 * What one step does, in a few plain words. Only what the step says is described: a title written in the rule is
 * quoted, values read from the mail are named, and anything else is pointed to "Détails" rather than guessed.
 */
function actionOf(step: Step): string {
  const args = isObj(step.args) ? step.args : {}
  const rest = Object.keys(args).filter((k) => k !== "title" && k !== "text" && k !== "owner" && k !== "task_id")
  const read = rest.map((k) => fieldOf(args[k])).filter((f): f is string => f !== null)
  const other = rest.length - read.length
  const extra = [
    read.length ? `avec ${read.map((f) => fieldLabel(f)).join(", ").replace(/, ([^,]*)$/, " et $1")} ${read.length > 1 ? "lus" : "lu"} dans le mail` : "",
    other ? `${plural(other, "autre valeur", "autres valeurs")} (voir Détails)` : "",
  ].filter(Boolean).join(", ")
  const tail = extra ? `, ${extra}` : ""
  switch (step.tool) {
    case "create_task": {
      const t = args.title
      const title = typeof t === "string" ? `la tâche « ${t} »` : fieldOf(t) ? `une tâche intitulée d’après ${fieldLabel(fieldOf(t)!)}` : t === undefined ? "une tâche" : "une tâche au titre calculé (voir Détails)"
      return `créer ${title}${tail}`
    }
    case "complete_task": return `clôturer la tâche correspondante${tail}`
    case "notify": {
      const t = args.text
      const to = typeof args.owner === "string" ? `notifier « ${args.owner} »` : "envoyer une notification"
      return `${to}${typeof t === "string" ? ` : « ${t} »` : t === undefined ? "" : " (texte calculé, voir Détails)"}${tail}`
    }
    default: return `utiliser l’outil inconnu « ${step.tool} »`
  }
}

function ConditionTree({ c }: { c: Condition }) {
  if (c.kind === "test") return <>{c.text}</>
  const word = c.kind === "all" ? " et " : " ou "
  if (c.items.every((x) => x.kind === "test")) return <>{c.items.map((x, i) => <span key={i}>{i > 0 && word}{(x as { text: string }).text}</span>)}</>
  // Mixed and/or: a list per group, so the grouping the server applies is the one read.
  return (
    <>
      {c.kind === "all" ? "toutes ces conditions sont vraies :" : "au moins une de ces conditions est vraie :"}
      <ul className="m-0 mt-0.5 flex list-disc flex-col gap-0.5 pl-5">{c.items.map((x, i) => <li key={i}><ConditionTree c={x} /></li>)}</ul>
    </>
  )
}

/**
 * One step condition in French, or "Condition à vérifier" when this page can't read all of it. The exact expression
 * is always one click away, as the server will evaluate it.
 */
export function ConditionView({ when, types, label }: { when: string; types: FieldTypes; label: string }) {
  const r = readCondition(when, types)
  return (
    <span className="flex flex-col gap-1">
      {r.ok ? <span>si <ConditionTree c={r.condition} /></span>
        : <span className="flex flex-wrap items-center gap-1.5"><Pill tone="warn">Condition à vérifier</Pill><span className="text-muted-foreground">cette page ne sait pas la traduire en entier ; le serveur l’applique telle qu’écrite.</span></span>}
      <More label={r.ok ? "Condition exacte" : "Voir la condition exacte"} className="text-meta">
        <p className="sr-only">{label}</p>
        <code className="block rounded bg-code px-2 py-1 font-mono whitespace-pre-wrap [overflow-wrap:anywhere]">{when}</code>
        {!r.ok && <p>Non traduite : {r.reason}.</p>}
      </More>
    </span>
  )
}

/**
 * A workflow as a sentence: "Quand …, si …, alors …". Each step keeps its own condition; a step without one says so,
 * so no condition reads as if it covered the steps after it.
 */
export function RuleSentence({ workflow, className }: { workflow: Workflow; className?: string }) {
  const steps = Array.isArray(workflow.steps) ? workflow.steps : []
  const types = fieldTypes(workflow.schema)
  const when = (s: Step, i: number) => (typeof s.when === "string"
    ? <ConditionView when={s.when} types={types} label={`Condition de l’étape ${i + 1}`} />
    : <span>dans tous les cas</span>)
  const head = <>Quand {triggerOf(String(workflow.kind))}</>
  if (steps.length === 0) return <p className={cn("m-0", className)}>{head} : aucune action.</p>
  if (steps.length === 1 && typeof steps[0].when !== "string") {
    return <p className={cn("m-0 [overflow-wrap:anywhere]", className)}>{head}, alors <strong className="font-medium">{actionOf(steps[0])}</strong>.</p>
  }
  if (steps.length === 1) {
    const s = steps[0]
    return (
      <div className={cn("flex flex-col gap-1 [overflow-wrap:anywhere]", className)}>
        <p className="m-0">{head},</p>
        <div className="flex flex-col gap-1 border-l-2 border-border pl-3">
          {when(s, 0)}
          <p className="m-0">alors <strong className="font-medium">{actionOf(s)}</strong>.</p>
        </div>
      </div>
    )
  }
  return (
    <div className={cn("flex flex-col gap-1 [overflow-wrap:anywhere]", className)}>
      <p className="m-0">{head}, dans l’ordre :</p>
      <ol className="m-0 flex list-none flex-col gap-2 p-0">
        {steps.map((s, i) => (
          <li key={i} className="flex gap-2">
            <span aria-hidden className="num mt-0.5 flex size-5 shrink-0 items-center justify-center rounded-full bg-muted text-[0.6875rem] text-muted-foreground">{i + 1}</span>
            <div className="flex min-w-0 flex-col gap-1">
              {when(s, i)}
              <p className="m-0">alors <strong className="font-medium">{actionOf(s)}</strong>.</p>
            </div>
          </li>
        ))}
      </ol>
    </div>
  )
}

/**
 * Said when the OPTIONS check of an action was not conclusive: the control stays hidden rather than offered on a guess,
 * and "Vérifier de nouveau" only asks OPTIONS again.
 */
export function Unverified({ what, checking, onRetry }: { what: string; checking: boolean; onRetry: () => void }) {
  return (
    <p className="m-0 flex flex-wrap items-center gap-x-2 gap-y-1 text-meta text-muted-foreground">
      <span>{what} : impossible de vérifier que ce serveur la propose.</span>
      <button type="button" onClick={onRetry} disabled={checking}
        className="min-h-7 rounded px-1 text-accent-text underline underline-offset-4 disabled:opacity-60 pointer-coarse:min-h-11">{checking ? "Vérification…" : "Vérifier de nouveau"}</button>
    </p>
  )
}
