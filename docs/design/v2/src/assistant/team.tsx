import { useEffect } from "react"
import { TelegramLogoIcon, GlobeIcon, MoonIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Switch } from "@/components/ui/switch"
import { Label } from "@/components/ui/label"
import { cn } from "@/lib/utils"
import { useShell } from "@/shell/shell"
import { SectionTitle, WhoName } from "./bits"
import { WHO, type Who } from "./model"
import { useStore } from "./store"

const PERSONAS: { who: Who; topic: string; role: string; may: string; never: string }[] = [
  { who: "coord", topic: "General", role: "Takes anything you say in General, routes it, sends the morning digest.", may: "Read work and sources, draft for your approval, create items", never: "Ask questions for another persona" },
  { who: "budget", topic: "Budget", role: "Bills, receipts, renewals, reminders.", may: "Read bill mail, create bill items, schedule reminders", never: "Pay anything" },
  { who: "ops", topic: "Tech", role: "Home services: NAS, backups, photo sync.", may: "Check, read logs, restart containers", never: "Delete files or change configuration without you" },
  { who: "shop", topic: "Shopping", role: "Watches prices you asked for and suggests.", may: "Read prices on listed shops, suggest with an expiry", never: "Buy or create accounts" },
]

export function Team() {
  const { v, run, setNav } = useStore()
  const { setTasks } = useShell()
  useEffect(() => setTasks([]), [setTasks])
  const owned = (w: Who) => v.workflows.filter((x) => x.owner === w).length
  return (
    <div className="mx-auto flex w-full max-w-4xl flex-col gap-7 p-4 @3xl:p-8">
      <header>
        <h1 className="font-heading text-2xl font-semibold tracking-tight">Team &amp; channels</h1>
        <p className="max-w-prose text-muted-foreground">Who does what, where they talk to you, and what they may never do.</p>
      </header>
      <section aria-labelledby="personas" className="flex flex-col gap-3">
        <SectionTitle id="personas">Personas</SectionTitle>
        <ul className="grid gap-3 @2xl:grid-cols-2">
          {PERSONAS.map((p) => (
            <li key={p.who} className="flex flex-col gap-2 rounded-xl border bg-card p-4">
              <div className="flex items-center gap-2"><WhoName who={p.who} /><span className="ml-auto text-xs text-muted-foreground">Telegram › {p.topic}</span></div>
              <p className="text-[13px]">{p.role}</p>
              <dl className="grid grid-cols-[3.5rem_1fr] gap-x-2 gap-y-1 text-xs">
                <dt className="text-muted-foreground">May</dt><dd>{p.may}</dd>
                <dt className="text-muted-foreground">Never</dt><dd>{p.never}</dd>
                <dt className="text-muted-foreground">Owns</dt><dd>{owned(p.who)} workflows</dd>
              </dl>
            </li>
          ))}
        </ul>
      </section>
      <section aria-labelledby="channels" className="flex flex-col gap-3">
        <SectionTitle id="channels">Channels</SectionTitle>
        <div className="flex flex-col divide-y rounded-xl border bg-card">
          <div className="flex flex-col gap-3 p-4">
            <div className="flex items-center gap-2"><TelegramLogoIcon weight="fill" className="text-info" /><span className="font-medium">Telegram · Famille · assistant</span><span className="ml-auto text-xs text-ok">connected</span></div>
            <ul className="grid gap-1.5 text-[13px] @lg:grid-cols-2">
              {(["coord", "budget", "ops", "shop"] as Who[]).map((w) => (
                <li key={w} className="flex items-center gap-2"><span className="w-20 shrink-0 text-muted-foreground">{WHO[w].topic}</span><span aria-hidden>→</span><WhoName who={w} plain /></li>
              ))}
            </ul>
            <ul className="flex flex-col gap-1 text-xs text-muted-foreground">
              <li>• A message in General goes to the Coordinator, who hands it on.</li>
              <li>• A persona asks its questions only in its own topic, never in General.</li>
              <li>• Answer here or in Telegram: one answer closes both, and the other place says so.</li>
            </ul>
            <Button variant="outline" size="sm" className="self-start" onClick={() => setNav({ tg: true })}>Show the Telegram panel</Button>
          </div>
          <div className="flex items-center gap-2 p-4"><GlobeIcon className="text-muted-foreground" /><span className="font-medium">This web app</span><span className="ml-auto text-xs text-muted-foreground">everything, including history and workflows</span></div>
          <div className="flex items-center gap-3 p-4">
            <MoonIcon className="text-muted-foreground" />
            <div className="min-w-0 flex-1"><Label htmlFor="quiet" className="font-medium">Quiet hours 21:00–07:30</Label><div className="text-xs text-muted-foreground">Only approvals for a broken service come through.</div></div>
            <Switch id="quiet" defaultChecked aria-label="Quiet hours" />
          </div>
        </div>
      </section>
      <section aria-labelledby="src" className="flex flex-col gap-3">
        <SectionTitle id="src">Sources</SectionTitle>
        <ul className="flex flex-col divide-y rounded-xl border bg-card">
          {v.sources.map((s) => (
            <li key={s.id} className="flex flex-col gap-2 p-4 @md:flex-row @md:items-center">
              <span aria-hidden className={cn("hidden size-2 rounded-full @md:block", s.ok ? "bg-ok" : "bg-warn")} />
              <div className="min-w-0 flex-1"><div className="font-medium [overflow-wrap:anywhere]">{s.name}</div><div className={cn("text-xs", s.ok ? "text-muted-foreground" : "text-warn")}>{s.ok ? `Last checked ${s.short}` : s.long}</div></div>
              {!s.ok && <Button size="sm" variant="outline" aria-label={`Reconnect — ${s.name}`} onClick={() => run({ type: "reconnect" })}>Reconnect</Button>}
            </li>
          ))}
        </ul>
      </section>
    </div>
  )
}
