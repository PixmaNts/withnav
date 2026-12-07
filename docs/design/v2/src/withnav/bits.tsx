import type { ReactNode } from "react"
import { cn } from "@/lib/utils"
import { CREW, type Crew } from "./data"

export function CrewName({ id, className, plain }: { id: Crew | string; className?: string; plain?: boolean }) {
  const c = CREW[id as Crew] ?? { name: id, color: "var(--color-muted-foreground)" }
  return (
    <span className={cn("inline-flex items-center gap-1.5", className)}>
      <span aria-hidden className="size-2 shrink-0 rounded-full" style={{ background: c.color }} />
      <span className={cn(!plain && "font-medium")}>{c.name}</span>
    </span>
  )
}

export function Label({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cn("text-[11px] font-medium uppercase tracking-wider text-muted-foreground", className)}>{children}</div>
}

export function Pill({ children, tone = "muted", className }: { children: ReactNode; tone?: "muted" | "accent" | "ok" | "bad" | "warn" | "info" | "sub"; className?: string }) {
  return (
    <span className={cn("inline-flex h-5 shrink-0 items-center gap-1 rounded-full px-2 text-[11px] font-medium whitespace-nowrap", {
      muted: "bg-muted text-muted-foreground", accent: "bg-tint text-accent-text", ok: "bg-ok/15 text-ok", bad: "bg-destructive/12 text-destructive",
      warn: "bg-warn/15 text-warn", info: "bg-info/15 text-info", sub: "bg-sub/15 text-sub",
    }[tone], className)}>{children}</span>
  )
}

export function Logo({ className }: { className?: string }) {
  // Compass beacon: the needle is the Captain's course (text), the rings are Nav's light (accent).
  return (
    <svg viewBox="0 0 24 24" aria-hidden className={cn("size-5", className)}>
      <path d="M12 3 a9 9 0 0 1 9 9" fill="none" stroke="var(--color-primary)" strokeWidth="1.6" strokeLinecap="round" />
      <path d="M12 6.5 a5.5 5.5 0 0 1 5.5 5.5" fill="none" stroke="var(--color-primary)" strokeWidth="1.6" strokeLinecap="round" opacity=".7" />
      <path d="M12 9 L14.2 20 L12 18.4 L9.8 20 Z" fill="var(--color-foreground)" />
    </svg>
  )
}

export function Mono({ children, className }: { children: ReactNode; className?: string }) {
  return <span className={cn("font-mono text-[12px]", className)}>{children}</span>
}

// `code` spans in short strings (titles, decisions). Nothing else is parsed.
export function Md({ text }: { text: string }) {
  return <>{text.split(/(`[^`]+`)/g).map((p, i) => p.startsWith("`") && p.endsWith("`") ? <code key={i} className="rounded bg-muted px-1 font-mono text-[0.92em]">{p.slice(1, -1)}</code> : p)}</>
}
