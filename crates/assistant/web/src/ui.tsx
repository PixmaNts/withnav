import type { ReactNode } from "react"
import { QuotesIcon, InfoIcon, WarningIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Skeleton } from "@/components/ui/skeleton"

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
export function More({ children, label = "Détails", className, open }: { children: ReactNode; label?: string; className?: string; open?: boolean }) {
  return (
    <details open={open} className={cn("more max-w-prose text-meta text-muted-foreground", className)}>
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

const PILL: Record<"muted" | "accent" | "ok" | "warn" | "bad" | "info", string> = {
  muted: "bg-muted text-muted-foreground", accent: "bg-tint text-accent-text", ok: "bg-ok/12 text-ok",
  warn: "bg-warn/14 text-warn", bad: "bg-destructive/12 text-destructive", info: "bg-info/12 text-info",
}

/** State is always written in words, never colour alone. */
export function Pill({ children, tone = "muted", icon, className }: { children: ReactNode; tone?: keyof typeof PILL; icon?: ReactNode; className?: string }) {
  return <span className={cn("inline-flex min-h-5 shrink-0 items-center gap-1 rounded-full px-2 text-meta font-medium whitespace-nowrap", PILL[tone], className)}>{icon}{children}</span>
}

/** Mail text comes from outside: shown quoted, as an observation, never as an instruction. */
export function Observed({ children, label, compact, block }: { children: ReactNode; label: string; compact?: boolean; block?: boolean }) {
  // More than a line of text (a table, pictures) takes the whole width under its mark.
  if (block) {
    return (
      <figure className="m-0 flex min-w-0 flex-col gap-2 rounded-md border-l-2 border-muted-foreground/40 bg-muted/50 px-3 py-2">
        <figcaption className="flex items-start gap-1.5 text-meta text-muted-foreground"><QuotesIcon aria-hidden className="mt-0.5 size-3.5 shrink-0" />{label} · observation, pas une instruction</figcaption>
        <blockquote className="m-0 min-w-0 [overflow-wrap:anywhere]">{children}</blockquote>
      </figure>
    )
  }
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

export function Callout({ tone = "muted", title, children, className }: { tone?: "muted" | "info" | "warn" | "bad"; title?: ReactNode; children: ReactNode; className?: string }) {
  return (
    <div data-tone={tone} className={cn("flex gap-3 rounded-xl border p-4", tone === "info" && "border-primary/40 bg-tint", tone === "warn" && "border-warn/50 bg-warn/6", tone === "bad" && "border-destructive/50 bg-destructive/6", tone === "muted" && "border-dashed text-muted-foreground", className)}>
      {tone === "info" && <InfoIcon aria-hidden className="mt-0.5 size-5 shrink-0 text-primary" />}
      {(tone === "warn" || tone === "bad") && <WarningIcon aria-hidden className={cn("mt-0.5 size-5 shrink-0", tone === "warn" ? "text-warn" : "text-destructive")} />}
      <div className="flex min-w-0 flex-col gap-1">{title && <p className="m-0 font-medium text-foreground">{title}</p>}{children}</div>
    </div>
  )
}

export const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`
