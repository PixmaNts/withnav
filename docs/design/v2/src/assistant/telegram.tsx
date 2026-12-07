import { TelegramLogoIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Seg } from "@/components/seg"
import { cn } from "@/lib/utils"
import { WHO, TOPICS, type Topic } from "./model"
import { useStore } from "./store"

// A stand-in for the family's Telegram group. Hidden from the agent bridge: it is another surface, not this app.
export function TelegramPanel({ className }: { className?: string }) {
  const { v, nav, setNav, run } = useStore()
  const msgs = v.telegram[nav.topic] ?? []
  const waiting = (t: Topic) => (v.telegram[t] ?? []).some((m) => m.buttons?.length)
  return (
    <section data-agent-hidden aria-label="Telegram (simulated)" className={cn("flex min-h-0 flex-col bg-sidebar", className)}>
      <header className="flex flex-col gap-2 border-b px-3 py-3">
        <div className="flex items-center gap-2">
          <TelegramLogoIcon className="size-4 text-info" weight="fill" aria-hidden />
          <span className="font-medium">Famille · assistant</span>
          <span className="ml-auto text-[11px] text-muted-foreground">Telegram, simulated</span>
        </div>
        <Seg label="Topic" value={nav.topic} onChange={(t) => setNav({ topic: t })} options={TOPICS.map((t) => ({
          value: t.id, label: t.name,
          badge: waiting(t.id) ? <span aria-label="waiting for you" className="size-1.5 rounded-full bg-accent-text" /> : undefined,
        }))} />
        <p className="text-[11px] text-muted-foreground">
          {TOPICS.find((t) => t.id === nav.topic)!.owner === "coord" ? "General goes to the Coordinator. No questions are asked here." : `Owned by ${WHO[TOPICS.find((t) => t.id === nav.topic)!.owner].name}. Its questions come only here.`}
        </p>
      </header>
      <ol className="flex min-h-0 flex-1 flex-col gap-3 overflow-auto px-3 py-3">
        {msgs.length === 0 && <li className="text-xs text-muted-foreground">No messages in this topic.</li>}
        {msgs.map((m, i) => {
          const me = m.who === "you"
          return (
            <li key={i} className={cn("flex max-w-[92%] flex-col gap-1", me && "self-end items-end")}>
              {!me && <span className="flex items-center gap-1.5 text-[11px] font-medium" style={{ color: WHO[m.who].color }}>{WHO[m.who].name}</span>}
              <div className={cn("rounded-xl px-3 py-2 text-[13px] whitespace-pre-line [overflow-wrap:anywhere]", me ? "bg-primary text-primary-foreground" : "bg-card border")}>{m.text}</div>
              {m.buttons && m.buttons.length > 0 && (
                <div className="grid w-full grid-cols-2 gap-1">
                  {m.buttons.map((b) => (
                    <Button key={b.label} size="sm" variant="outline" className={cn("pressable h-auto min-h-7 py-1 whitespace-normal", m.buttons!.length % 2 && "last:col-span-2")} onClick={() => run(b.cmd)}>{b.label}</Button>
                  ))}
                </div>
              )}
              {m.note && <span className="text-[11px] text-muted-foreground">{m.note}</span>}
              <span className="text-[10px] text-muted-foreground num">{m.t}</span>
            </li>
          )
        })}
      </ol>
    </section>
  )
}
