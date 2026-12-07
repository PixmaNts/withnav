import { createContext, useContext, useEffect, useMemo, useState, useSyncExternalStore, type ReactNode } from "react"
import { RobotIcon, ShieldCheckIcon, ArrowClockwiseIcon, PlayIcon, XIcon } from "@phosphor-icons/react"
import { agent, currentConfirm, subscribeConfirm } from "@/agent/bridge"
import { Seg } from "@/components/seg"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select"
import { cn, type Dataset } from "@/lib/utils"

export type Product = "assistant" | "withnav"
export type Frame = "desktop" | "phone"
export type AgentTask = { label: string; note: string; steps: { ref: string; action: string; args?: unknown[] }[] }
type Screen = { id: string; label: string }

type Shell = {
  product: Product
  frame: Frame
  data: Dataset
  theme: string
  screen: string
  setScreen: (id: string) => void
  setTasks: (tasks: AgentTask[]) => void
}
const Ctx = createContext<Shell | null>(null)
export const useShell = () => useContext(Ctx)!

const FAMILIES = ["moss", "tide", "ayu", "nord"] as const
const DEFAULTS: Record<Product, { theme: string; screen: string }> = {
  assistant: { theme: "moss-light", screen: "today" },
  withnav: { theme: "tide-dark", screen: "session" },
}

export function ShellView({ screens, render }: {
  screens: Record<Product, Screen[]>
  render: (product: Product) => ReactNode
}) {
  const [product, setProduct] = useState<Product>("assistant")
  const [frame, setFrame] = useState<Frame>("desktop")
  const [data, setData] = useState<Dataset>("demo")
  const [themes, setThemes] = useState({ assistant: DEFAULTS.assistant.theme, withnav: DEFAULTS.withnav.theme })
  const [screenOf, setScreenOf] = useState({ assistant: DEFAULTS.assistant.screen, withnav: DEFAULTS.withnav.screen })
  const [agentOpen, setAgentOpen] = useState(false)
  const [tasks, setTasks] = useState<AgentTask[]>([])
  const theme = themes[product]
  const [family, mode] = theme.split("-") as [string, "light" | "dark"]
  const setTheme = (f: string, m: string) => setThemes((t) => ({ ...t, [product]: `${f}-${m}` }))

  useEffect(() => {
    document.documentElement.dataset.theme = theme
    document.documentElement.style.colorScheme = mode
  }, [theme, mode])

  const shell = useMemo<Shell>(() => ({
    product, frame, data, theme, screen: screenOf[product],
    setScreen: (id) => setScreenOf((s) => ({ ...s, [product]: id })),
    setTasks,
  }), [product, frame, data, theme, screenOf])

  return (
    <Ctx.Provider value={shell}>
      <div className="flex h-dvh flex-col overflow-hidden bg-background text-foreground">
        <header
          data-agent-hidden
          className="sticky top-0 z-40 flex flex-wrap items-center gap-x-4 gap-y-2 border-b bg-sidebar/95 px-4 py-2 backdrop-blur pt-[max(0.5rem,env(safe-area-inset-top))]"
        >
          <div className="flex items-center gap-2">
            <span className="size-2.5 rounded-full bg-nav" aria-hidden />
            <span className="font-heading text-[15px] font-semibold">Design v2</span>
            <Badge variant="outline" className="font-normal text-muted-foreground">reference · mock data</Badge>
          </div>
          <Seg label="Product" value={product} onChange={setProduct} options={[
            { value: "assistant", label: "Personal assistant" }, { value: "withnav", label: "WithNav" },
          ]} />
          <Seg label="Screen" value={screenOf[product]} onChange={(v) => shell.setScreen(v)} options={screens[product].map((s) => ({ value: s.id, label: s.label }))} className="max-w-[min(100%,58rem)]" />
          <div className="ml-auto flex flex-wrap items-center gap-2">
            <Seg label="Width" value={frame} onChange={setFrame} options={[{ value: "desktop", label: "Desktop" }, { value: "phone", label: "Phone" }]} />
            <Seg label="Data" value={data} onChange={setData} options={[{ value: "demo", label: "Demo" }, { value: "worst", label: "Worst case" }, { value: "empty", label: "Empty" }]} />
            <Select value={family} onValueChange={(v) => v && setTheme(String(v), mode)}>
              <SelectTrigger aria-label="Theme" size="sm" className="w-24 capitalize"><SelectValue /></SelectTrigger>
              <SelectContent>{FAMILIES.map((f) => <SelectItem key={f} value={f} className="capitalize">{f}</SelectItem>)}</SelectContent>
            </Select>
            <Seg label="Mode" value={mode} onChange={(m) => setTheme(family, m)} options={[{ value: "light", label: "Light" }, { value: "dark", label: "Dark" }]} />
            <Button variant="outline" size="sm" aria-pressed={agentOpen} onClick={() => setAgentOpen((o) => !o)}><RobotIcon /> Agent bridge</Button>
          </div>
        </header>
        <main className={cn("flex min-h-0 flex-1", frame === "phone" ? "items-start justify-center gap-6 overflow-auto p-6" : "overflow-hidden")}>
          {render(product)}
        </main>
      </div>
      <AgentPanel open={agentOpen} onOpenChange={setAgentOpen} tasks={tasks} />
      <ConfirmPrompt />
    </Ctx.Provider>
  )
}

// The phone frame is a size, not a fake device: no status bar, just the 390 px width and the safe areas.
export function Frame({ children, className }: { children: ReactNode; className?: string }) {
  const { frame } = useShell()
  return frame === "phone" ? (
    <div className={cn("@container relative flex h-[844px] w-[390px] shrink-0 flex-col overflow-hidden rounded-[28px] border bg-background shadow-xl", className)}>{children}</div>
  ) : (
    <div className={cn("@container relative flex min-h-0 min-w-0 flex-1 flex-col", className)}>{children}</div>
  )
}

function AgentPanel({ open, onOpenChange, tasks }: { open: boolean; onOpenChange: (o: boolean) => void; tasks: AgentTask[] }) {
  const [snap, setSnap] = useState<ReturnType<typeof agent.snapshot>>([])
  const [log, setLog] = useState<{ label: string; ok: boolean; text: string }[]>([])
  const refresh = () => setSnap(agent.snapshot().filter((e) => !e.offPage && e.component !== "more"))
  useEffect(() => { if (open) refresh() }, [open])
  const run = async (t: AgentTask) => {
    const r = await agent.act({ steps: t.steps })
    setLog((l) => [{ label: t.label, ok: r.ok, text: r.ok ? "Done." : r.error?.message ?? "Refused." }, ...l].slice(0, 6))
    refresh()
  }
  const confirms = snap.filter((e) => e.confirm)
  return (
    // Not a modal on purpose: the bridge only acts on what is in front, so a dialog would make the page read-only.
    !open ? null : (
      <aside data-agent-hidden aria-label="Agent bridge" className="fixed inset-y-0 right-0 z-50 flex w-[420px] max-w-[92vw] flex-col border-l bg-popover text-popover-foreground shadow-2xl animate-in slide-in-from-right-8 fade-in-0 duration-200 ease-out">
        <header className="flex items-start gap-2 p-4">
          <div className="min-w-0 flex-1">
            <h2 className="font-heading text-base font-semibold">Agent bridge</h2>
            <p className="text-muted-foreground">
              UI SDK's createAgent: an agent reads the components on screen and acts through them, without screenshots.
              Controls marked for a person always wait for you.
            </p>
          </div>
          <Button size="icon-sm" variant="ghost" aria-label="Close the agent bridge" onClick={() => onOpenChange(false)}><XIcon /></Button>
        </header>
        <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-auto px-4 pb-6">
          <section className="flex flex-col gap-2">
            <h3 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">Try an agent on this screen</h3>
            {tasks.length === 0 && <p className="text-muted-foreground">No scripted task for this screen.</p>}
            {tasks.map((t) => (
              <div key={t.label} className="flex items-start gap-3 rounded-lg border p-3">
                <div className="min-w-0 flex-1">
                  <div className="font-medium">{t.label}</div>
                  <div className="text-xs text-muted-foreground">{t.note}</div>
                </div>
                <Button size="sm" variant="outline" onClick={() => run(t)}><PlayIcon /> Run</Button>
              </div>
            ))}
            {log.map((l, i) => (
              <div key={i} className={cn("rounded-md px-3 py-2 text-xs", l.ok ? "bg-tint" : "bg-destructive/10 text-destructive")}>
                <b>{l.label}:</b> {l.text}
              </div>
            ))}
          </section>
          <section className="flex flex-col gap-2">
            <div className="flex items-center gap-2">
              <h3 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">What the agent sees</h3>
              <span className="text-xs text-muted-foreground">{snap.length} components · {confirms.length} need you</span>
              <Button size="icon-sm" variant="ghost" className="ml-auto" aria-label="Refresh the snapshot" onClick={refresh}><ArrowClockwiseIcon /></Button>
            </div>
            <ul className="flex flex-col divide-y rounded-lg border">
              {snap.slice(0, 80).map((e) => (
                <li key={e.ref} className="flex flex-col gap-0.5 px-3 py-2 text-xs">
                  <div className="flex items-center gap-2">
                    <span className="font-mono text-[11px] text-muted-foreground">{e.component}</span>
                    <span className="min-w-0 truncate font-medium">{e.label ?? <i className="text-destructive">no name</i>}</span>
                  </div>
                  <div className="font-mono text-[11px] text-muted-foreground">{e.actions.join(" · ") || "read only"}</div>
                  {e.confirm && <div className="flex items-center gap-1 text-accent-text"><ShieldCheckIcon /> Needs you: {e.confirm}</div>}
                </li>
              ))}
            </ul>
          </section>
        </div>
      </aside>
    )
  )
}

function ConfirmPrompt() {
  const p = useSyncExternalStore(subscribeConfirm, currentConfirm)
  return (
    <AlertDialog open={!!p} onOpenChange={(o) => { if (!o) p?.resolve(false) }}>
      <AlertDialogContent data-agent-hidden>
        <AlertDialogHeader>
          <AlertDialogTitle>An agent wants to act for you</AlertDialogTitle>
          <AlertDialogDescription>
            <span className="block text-foreground">{p?.action.confirm}</span>
            <span className="mt-2 block">It asked to {p?.action.action} “{p?.action.label}”. Only you can allow it.</span>
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <Button variant="outline" onClick={() => p?.resolve(false)} autoFocus>Deny</Button>
          <Button onClick={() => p?.resolve(true)}>Allow once</Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
