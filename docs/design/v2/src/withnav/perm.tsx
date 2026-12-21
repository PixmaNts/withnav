import { useState } from "react"
import { FilePlusIcon, PencilSimpleIcon, TerminalIcon, ShieldCheckIcon, LockSimpleIcon, CheckIcon, XIcon, CaretRightIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Spinner } from "@/components/ui/spinner"
import { cn } from "@/lib/utils"
import { Pill } from "./bits"
import { useNav, type Perm } from "./store"

export type Call = {
  id: string; tool: "bash" | "edit" | "write"; agent: string; title: string; path?: string
  lines?: { kind: "add" | "del" | "ctx"; text: string }[]
  compound?: { cmd: string; note: string; hot?: boolean }[]
  consequence?: string; reason?: string; always?: string; protected?: boolean
  review?: { conclusion: string; basis: string; consequence: string; at: string }
}
const ICON = { bash: TerminalIcon, edit: PencilSimpleIcon, write: FilePlusIcon }

// Owner-only: an agent driving this page must never answer for the Captain.
const confirmText = (c: Call, a: string) => `${a} ${c.agent}'s call: ${c.compound ? c.compound.map((x) => x.cmd).join(" ") : c.title + (c.path ? " " + c.path : "")}`

export function PermissionCard({ call, perm }: { call: Call; perm: Perm }) {
  const { answer, hold } = useNav()
  const [msg, setMsg] = useState("")
  const [why, setWhy] = useState(false)
  const Icon = ICON[call.tool] ?? ShieldCheckIcon
  const waiting = !perm.answer && perm.review !== "allowed"
  const name = `Permission: ${call.agent} wants to use ${call.tool}`
  return (
    <section aria-label={name} className={cn("rounded-lg border bg-card", waiting && "border-primary/50 shadow-[0_0_0_3px_color-mix(in_oklab,var(--color-primary)_12%,transparent)]")}>
      <header className="flex flex-wrap items-center gap-2 border-b px-3 py-2">
        <Icon className="size-4 text-muted-foreground" aria-hidden />
        <span className="font-medium">{call.title}</span>
        {call.path && <span className="min-w-0 truncate font-mono text-[12px] text-info" title={call.path}>{call.path}</span>}
        {call.lines && call.tool !== "bash" && <span className="text-xs text-muted-foreground">+{call.lines.filter((l) => l.kind === "add").length}</span>}
        <span className="ml-auto text-xs text-muted-foreground">{call.agent}</span>
      </header>
      <div className="flex flex-col gap-2.5 p-3">
        {call.reason && <p className="text-muted-foreground">{call.reason}</p>}
        {call.compound ? (
          <div className="flex flex-col gap-2">
            <pre className="overflow-x-auto rounded-md bg-code px-3 py-2 font-mono text-[12px] whitespace-pre-wrap text-code-foreground [overflow-wrap:anywhere]">$ {call.compound.map((c) => c.cmd).join(" ")}</pre>
            <ol className="flex flex-col gap-1" aria-label="The line, split into its commands">
              {call.compound.filter((c) => c.cmd !== "&&" && c.cmd !== ";").map((c, i) => (
                <li key={i} className={cn("grid grid-cols-[1.25rem_minmax(0,1fr)] gap-2 rounded-md px-2 py-1 text-[12px]", c.hot && "bg-warn/10")}>
                  <span className="num text-muted-foreground">{i + 1}</span>
                  <span><span className={cn("font-mono", c.hot && "text-warn")}>{c.cmd}</span> <span className="text-muted-foreground">— {c.note}</span></span>
                </li>
              ))}
            </ol>
            <p className="text-xs text-muted-foreground">Split to explain it only: the line runs or is refused as a whole.</p>
          </div>
        ) : call.lines && (
          <pre className="max-h-56 overflow-auto rounded-md bg-code py-2 font-mono text-[12px] leading-relaxed text-code-foreground">
            {call.lines.map((l, i) => <div key={i} className={cn("px-3", l.kind === "add" && "bg-ok/10 text-ok", l.kind === "del" && "bg-destructive/10 text-destructive")}>{l.text || " "}</div>)}
          </pre>
        )}
        {call.consequence && <p className="text-[13px]"><span className="text-muted-foreground">Consequence:</span> {call.consequence}</p>}

        {waiting && <ReviewLine perm={perm} call={call} />}
        {waiting && (
          <div className="flex flex-col gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <Button size="sm" className="pressable" aria-label={`Once — ${call.title}`} data-agent-confirm={confirmText(call, "Allow once")} onClick={() => answer(call.id, "once")}>Once</Button>
              {call.always && <Button size="sm" variant="outline" className="pressable" aria-label={`${call.always} — ${call.title}`} data-agent-confirm={confirmText(call, call.always + ":")} onClick={() => answer(call.id, "always")}>{call.always}</Button>}
              <Button size="sm" variant="outline" className="pressable" aria-label={`Reject — ${call.title}`} onClick={() => answer(call.id, "reject", msg)}>Reject</Button>
              {perm.review === "reviewing" && <Button size="sm" variant="ghost" className="pressable" aria-label={`Hold for me — ${call.title}`} onClick={() => hold(call.id)}>Hold for me</Button>}
            </div>
            <Input aria-label="Reject message (optional)" placeholder="Reject message (optional)" value={msg} onChange={(e) => setMsg(e.target.value)} className="h-8 max-w-md text-[13px]" />
          </div>
        )}
        {!waiting && <Outcome perm={perm} />}
        {!waiting && perm.review === "allowed" && call.review && (
          <details className="group text-[13px]" open={why} onToggle={(e) => setWhy((e.target as HTMLDetailsElement).open)}>
            <summary className="flex cursor-pointer list-none items-center gap-1 text-xs text-muted-foreground hover:text-foreground">
              <CaretRightIcon className="size-3 transition-transform group-open:rotate-90" aria-hidden /> Why Metacognition allowed it · {call.review.at}
            </summary>
            <ReviewText r={call.review} className="mt-2" />
          </details>
        )}
        {call.protected && <p className="flex items-center gap-1.5 text-[11px] text-muted-foreground"><LockSimpleIcon className="size-3" aria-hidden /> Protected: only you can answer.</p>}
      </div>
    </section>
  )
}

function ReviewText({ r, className }: { r: NonNullable<Call["review"]>; className?: string }) {
  return (
    <div className={cn("flex flex-col gap-0.5", className)}>
      <div>{r.conclusion}</div>
      <div className="text-xs text-muted-foreground">Relied on: {r.basis}</div>
      <div className="text-xs text-muted-foreground">Consequence: {r.consequence}</div>
    </div>
  )
}

function ReviewLine({ perm, call }: { perm: Perm; call: Call }) {
  switch (perm.review) {
    case "reviewing":
      return <div role="status" className="flex items-center gap-2 text-xs text-muted-foreground"><Spinner className="size-3.5" /> Metacognition is reviewing… you can answer at any time.</div>
    case "wait":
      return (
        <div role="status" className="flex flex-col gap-2 rounded-md border border-warn/40 bg-warn/5 p-2.5 text-[13px]">
          <Pill tone="warn" className="self-start">Waiting for you</Pill>
          {call.review && <ReviewText r={call.review} />}
        </div>
      )
    case "held":
      return <div role="status" className="text-xs text-muted-foreground">Held for you: the review stopped.</div>
    case "unavailable":
      return <div role="status" className="text-xs text-muted-foreground">No review; your call.</div>
    default:
      return null
  }
}

function Outcome({ perm }: { perm: Perm }) {
  const ok = (t: string) => <div role="status" className="flex items-center gap-1.5 text-[13px]"><CheckIcon className="size-4 text-ok" aria-hidden />{t}</div>
  const base = perm.review === "allowed" ? ok("Allowed once by Metacognition.")
    : perm.answer === "once" ? ok("Allowed once.")
    : perm.answer === "always" ? ok("Allowed for this folder.")
    : <div role="status" className="flex items-center gap-1.5 text-[13px]"><XIcon className="size-4 text-destructive" aria-hidden />Denied. {perm.message || "Nav proposes an alternative."}</div>
  return <div className="flex flex-col gap-1">{base}{perm.review === "cancelled" && <div className="text-xs text-muted-foreground">Review cancelled: you answered first.</div>}</div>
}
