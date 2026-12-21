import type { ReactNode } from "react"
import NumberFlow from "@number-flow/react"
import { WHO, type Who } from "./model"
import { cn } from "@/lib/utils"

// People and personas are a colour dot and a name. No decorative avatars.
export function WhoName({ who, className, plain }: { who: Who; className?: string; plain?: boolean }) {
  const w = WHO[who]
  return (
    <span className={cn("inline-flex min-w-0 items-center gap-1.5", className)}>
      <span aria-hidden className="size-2 shrink-0 rounded-full" style={{ background: w.color }} />
      <span className={cn("min-w-0 truncate", !plain && "font-medium")}>{w.name}</span>
    </span>
  )
}

export function SectionTitle({ children, count, aside, id }: { children: ReactNode; count?: number; aside?: ReactNode; id?: string }) {
  return (
    <div className="flex items-baseline gap-2 px-0.5">
      <h2 id={id} className="font-heading text-[15px] font-semibold tracking-tight">{children}</h2>
      {count !== undefined && (
        <span className="num text-xs text-muted-foreground"><NumberFlow value={count} /></span>
      )}
      {aside && <div className="ml-auto flex items-center gap-2 text-xs text-muted-foreground">{aside}</div>}
    </div>
  )
}

export function Tone({ tone, children }: { tone: "accent" | "ok" | "neutral"; children: ReactNode }) {
  return (
    <span className={cn(
      "inline-flex h-5 max-w-full items-center gap-1 truncate rounded-full px-2 text-[11px] font-medium whitespace-nowrap",
      tone === "accent" && "bg-tint text-accent-text",
      tone === "ok" && "bg-ok/12 text-ok",
      tone === "neutral" && "bg-muted text-muted-foreground",
    )}>{children}</span>
  )
}

export function Facts({ rows }: { rows: [string, string][] }) {
  return (
    <dl className="grid grid-cols-[minmax(6rem,auto)_1fr] gap-x-4 gap-y-2 text-[13px]">
      {rows.map(([k, v]) => (
        <div key={k} className="contents">
          <dt className="text-muted-foreground">{k}</dt>
          <dd className="min-w-0 [overflow-wrap:anywhere]">{v}</dd>
        </div>
      ))}
    </dl>
  )
}
