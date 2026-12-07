import type { ReactNode } from "react"
import NumberFlow from "@number-flow/react"
import {
  SunIcon, TrayIcon, FlowArrowIcon, UsersThreeIcon, ChatCircleIcon, TelegramLogoIcon, ReceiptIcon, QuestionIcon, HeartbeatIcon,
  FastForwardIcon, ArrowCounterClockwiseIcon, CaretLeftIcon,
} from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Toaster } from "@/components/ui/toast"
import { cn } from "@/lib/utils"
import { Frame, useShell } from "@/shell/shell"
import { AssistantStore, useStore } from "./store"
import { Today } from "./today"
import { Detail, Work } from "./work"
import { Studio, Workflows } from "./studio"
import { Team } from "./team"
import { Ask } from "./ask"
import { TelegramPanel } from "./telegram"

export const ASSISTANT_SCREENS = [
  { id: "today", label: "Today" }, { id: "work", label: "Work" }, { id: "detail", label: "Work detail" },
  { id: "workflows", label: "Workflows" }, { id: "studio", label: "Studio" }, { id: "team", label: "Team & channels" }, { id: "ask", label: "Ask" },
]
const NAV = [
  { id: "today", label: "Today", icon: SunIcon, also: [] as string[] },
  { id: "work", label: "Work", icon: TrayIcon, also: ["detail"] },
  { id: "workflows", label: "Workflows", icon: FlowArrowIcon, also: ["studio"] },
  { id: "team", label: "Team", icon: UsersThreeIcon, also: [] },
  { id: "ask", label: "Ask", icon: ChatCircleIcon, also: [] },
]

export function AssistantApp() {
  return <AssistantStore><Layout /><Toaster /></AssistantStore>
}

function Screen() {
  const { screen } = useShell()
  switch (screen) {
    case "work": return <Work />
    case "detail": return <Detail />
    case "workflows": return <Workflows />
    case "studio": return <Studio />
    case "team": return <Team />
    case "ask": return <Ask />
    default: return <Today />
  }
}

function Layout() {
  const { frame, screen, setScreen } = useShell()
  const { v, nav, setNav } = useStore()
  const needCount = v.needs.filter((n) => n.open).length
  const active = NAV.find((n) => n.id === screen || n.also.includes(screen))?.id

  if (frame === "phone") {
    const title = ASSISTANT_SCREENS.find((x) => x.id === screen)?.label
    const sub = screen === "detail" || screen === "studio"
    return (
      <>
        <Frame>
          <header className="flex h-12 shrink-0 items-center gap-2 border-b px-3 pt-[env(safe-area-inset-top)]">
            {sub ? (
              <Button variant="ghost" size="sm" className="-ml-1" onClick={() => setScreen(screen === "detail" ? "work" : "workflows")}><CaretLeftIcon /> {screen === "detail" ? "Work" : "Workflows"}</Button>
            ) : <span className="font-heading text-[17px] font-semibold">{title}</span>}
          </header>
          <div className="@container min-h-0 flex-1 overflow-auto overscroll-contain"><Screen /></div>
          <nav aria-label="Sections" className="grid shrink-0 grid-cols-5 border-t bg-sidebar pb-[max(0.25rem,env(safe-area-inset-bottom))]">
            {NAV.map((n) => (
              <button key={n.id} type="button" aria-current={active === n.id ? "page" : undefined} onClick={() => setScreen(n.id)}
                className={cn("relative flex h-14 flex-col items-center justify-center gap-0.5 text-[11px] text-muted-foreground", active === n.id && "text-accent-text")}>
                <n.icon className="size-5" weight={active === n.id ? "fill" : "regular"} aria-hidden />
                {n.label}
                {n.id === "today" && needCount > 0 && <span className="absolute top-2 left-1/2 ml-2 flex h-4 min-w-4 items-center justify-center rounded-full bg-primary px-1 text-[10px] text-primary-foreground num">{needCount}</span>}
              </button>
            ))}
          </nav>
        </Frame>
        <div className="flex w-[360px] shrink-0 flex-col gap-4">
          <TelegramPanel className="h-[640px] overflow-hidden rounded-[20px] border" />
          <Simulate vertical />
        </div>
      </>
    )
  }
  return (
    <Frame className="flex-row">
      <nav aria-label="Sections" className="flex w-56 shrink-0 flex-col gap-1 border-r bg-sidebar p-3 max-[900px]:w-16">
        <div className="mb-3 flex items-center gap-2 px-2 py-1">
          <span aria-hidden className="size-2.5 rounded-full bg-nav" />
          <span className="font-heading text-[15px] font-semibold max-[900px]:hidden">Assistant</span>
        </div>
        {NAV.map((n) => (
          <button key={n.id} type="button" aria-current={active === n.id ? "page" : undefined} onClick={() => setScreen(n.id)}
            className={cn("flex h-9 items-center gap-2.5 rounded-md px-2.5 text-left text-muted-foreground hover:bg-muted hover:text-foreground", active === n.id && "bg-tint text-accent-text hover:bg-tint hover:text-accent-text")}>
            <n.icon className="size-4.5 shrink-0" weight={active === n.id ? "fill" : "regular"} aria-hidden />
            <span className="flex-1 max-[900px]:hidden">{n.id === "team" ? "Team & channels" : n.label}</span>
            {n.id === "today" && needCount > 0 && <span className="num rounded-full bg-primary px-1.5 text-[11px] text-primary-foreground max-[900px]:hidden"><NumberFlow value={needCount} /></span>}
          </button>
        ))}
        <div className="mt-auto flex flex-col gap-2 max-[900px]:hidden">
          <Simulate />
          <Button variant="ghost" size="sm" className="justify-start text-muted-foreground" onClick={() => setNav({ tg: !nav.tg })}>
            <TelegramLogoIcon /> {nav.tg ? "Hide" : "Show"} Telegram
          </Button>
        </div>
      </nav>
      <div className="@container min-h-0 min-w-0 flex-1 overflow-auto"><Screen /></div>
      {nav.tg && <TelegramPanel className="w-[22rem] shrink-0 border-l max-[1200px]:hidden" />}
    </Frame>
  )
}

// The simulation controls belong to the prototype, not the product: hidden from agents, set apart visually.
function Simulate({ vertical }: { vertical?: boolean }) {
  const { s, run } = useStore()
  const B = ({ children, onClick, disabled, label }: { children: ReactNode; onClick: () => void; disabled?: boolean; label: string }) => (
    <button type="button" disabled={disabled} onClick={onClick} className="flex items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-muted-foreground hover:bg-muted hover:text-foreground disabled:pointer-events-none disabled:opacity-40">
      {children}<span className="min-w-0 flex-1">{label}</span>
    </button>
  )
  return (
    <section data-agent-hidden aria-label="Simulate" className={cn("flex flex-col gap-0.5 rounded-lg border border-dashed p-1.5", vertical && "bg-card")}>
      <div className="px-2 pt-1 pb-0.5 text-[10px] font-medium uppercase tracking-wider text-muted-foreground">Simulate</div>
      <B label="A clear receipt arrives" disabled={!!s.receipt} onClick={() => run({ type: "receipt", kind: "clear" })}><ReceiptIcon /></B>
      <B label="An ambiguous receipt arrives" disabled={!!s.receipt} onClick={() => run({ type: "receipt", kind: "ambiguous" })}><QuestionIcon /></B>
      <B label="photo-sync recovers alone" disabled={!(s.incident === "open" || s.incident === "declined")} onClick={() => run({ type: "recover" })}><HeartbeatIcon /></B>
      <B label="Jump to Friday" disabled={s.day >= 4} onClick={() => run({ type: "advance" })}><FastForwardIcon /></B>
      <B label="Reset" onClick={() => run({ type: "reset" })}><ArrowCounterClockwiseIcon /></B>
    </section>
  )
}
