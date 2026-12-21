import { CheckCircleIcon, ArrowCounterClockwiseIcon, MinusCircleIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { cn, midTrunc } from "@/lib/utils"
import { Glyph } from "./glyph"
import { Tone, WhoName } from "./bits"
import { WHO, type Ack, type Cmd, type Need } from "./model"
import { useStore } from "./store"

// A decision that needs the owner. The same card on Today and in Work detail; one answer closes it everywhere.
export function NeedCard({ need, compact }: { need: Need; compact?: boolean }) {
  const { run, openItem } = useStore()
  const multi = need.options.length > 2
  return (
    <article aria-labelledby={`need-${need.id}`} className="rounded-xl border bg-card p-4 shadow-xs @container/need">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
        <Tone tone="accent">{need.kind}</Tone>
        <WhoName who={need.who} plain />
        {WHO[need.who].name !== need.domain && <><span aria-hidden>·</span><span>{need.domain}</span></>}
        <span className="ml-auto">{need.when}</span>
      </div>
      <h3 id={`need-${need.id}`} className="mt-2 text-[15px] font-semibold leading-snug [overflow-wrap:anywhere]">
        {compact ? need.title : (
          <button type="button" className="text-left hover:underline underline-offset-4 decoration-border" onClick={() => openItem(need.item)}>{need.title}</button>
        )}
      </h3>
      <p className="mt-1 text-muted-foreground [overflow-wrap:anywhere]">{need.context}</p>
      {need.evidence.length > 0 && (
        <ul className="mt-3 flex flex-wrap gap-1.5" aria-label="Evidence">
          {need.evidence.map((e) => (
            <li key={e.text} className={cn("inline-flex max-w-full items-center gap-1.5 rounded-md border bg-background px-2 py-1 text-xs", e.bad && "border-destructive/30 text-destructive")}>
              <Glyph icon={e.icon} className="size-3.5" /><span className="min-w-0 truncate" title={e.text}>{midTrunc(e.text, 44)}</span>
            </li>
          ))}
        </ul>
      )}
      <div className={cn("mt-4 flex gap-2", multi ? "flex-col @md/need:flex-row" : "flex-wrap")}>
        {need.options.map((o) => (
          <Button
            key={o.label}
            variant={o.variant ?? "default"}
            aria-label={multi ? `${o.label} — receipt R-1207` : `${o.label} — ${need.title}`}
            data-agent-confirm={o.confirm}
            onClick={() => run(o.cmd)}
            className={cn("pressable", multi && "h-auto flex-1 flex-col items-start gap-0 py-2 text-left whitespace-normal")}
          >
            <span>{o.label}</span>
            {o.sub && <span className="text-xs font-normal text-muted-foreground">{o.sub}</span>}
          </Button>
        ))}
      </div>
      <p className="mt-3 flex items-start gap-1.5 text-xs text-muted-foreground">
        <Glyph icon={need.footIcon} className="mt-px size-3.5" />{need.foot}
      </p>
    </article>
  )
}

// After an answer, the card stays where it was and says what happened, with Undo when undo is honest.
export function AckCard({ id, ack, title }: { id: string; ack: Ack; title: string }) {
  const { run } = useStore()
  const undo: Cmd | null = id === "pay" ? { type: "undoPaid" } : id === "offer" ? { type: "undoOffer" } : null
  const Icon = ack.tone === "muted" ? MinusCircleIcon : CheckCircleIcon
  return (
    <div role="status" className="flex items-start gap-3 rounded-xl border border-dashed bg-card/60 p-4">
      <Icon aria-hidden weight="fill" className={cn("mt-0.5 size-5 shrink-0", ack.tone === "muted" ? "text-muted-foreground" : "text-ok")} />
      <div className="min-w-0 flex-1">
        <div className="font-medium [overflow-wrap:anywhere]">{ack.text ?? title}</div>
        {ack.sub && <div className="text-xs text-muted-foreground">{ack.sub}</div>}
      </div>
      {ack.undo && undo && (
        <Button size="sm" variant="ghost" aria-label={`Undo — ${title}`} onClick={() => run(undo)} className="pressable">
          <ArrowCounterClockwiseIcon /> Undo
        </Button>
      )}
    </div>
  )
}
