import { useEffect, type ReactNode } from "react"
import { ChatsCircleIcon, BrainIcon, FolderSimpleIcon, FlowArrowIcon, GearSixIcon, SlidersHorizontalIcon, CaretRightIcon, PlusIcon, BellSlashIcon, ListIcon, SidebarSimpleIcon, MagnifyingGlassIcon, BellRingingIcon, XIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Kbd } from "@/components/ui/kbd"
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover"
import { Toaster } from "@/components/ui/toast"
import { cn } from "@/lib/utils"
import { Frame, useShell } from "@/shell/shell"
import { CrewName, Logo, Pill } from "./bits"
import { NavStore, useNav } from "./store"
import { SessionView } from "./session"
import { RightPanel } from "./panel"
import { SubagentView } from "./subagent"
import { Palette } from "./palette"
import { NeedsView, WaitingList } from "./needs"
import { PipelineView } from "./pipeline"
import { StudioView } from "./studio"
import { SettingsView } from "./settings"
import { MemoryView } from "./memory"
import { ProjectsView } from "./projects"

export const WITHNAV_SCREENS = [
  { id: "session", label: "Session" }, { id: "needs", label: "Waiting for you" }, { id: "palette", label: "Palette" }, { id: "models", label: "Model picker" },
  { id: "subagent", label: "Subagent" }, { id: "pipeline", label: "Pipeline" }, { id: "studio", label: "InstinctFlow" }, { id: "settings", label: "Settings" },
  { id: "memory", label: "Memory" }, { id: "projects", label: "Projects" },
]

export function WithNavApp() {
  return <NavStore><Layout /><Palette /><Toaster /></NavStore>
}

function Main() {
  const { screen } = useShell()
  switch (screen) {
    case "subagent": return <SubagentView />
    case "needs": return <NeedsView />
    case "pipeline": return <PipelineView />
    case "studio": return <StudioView />
    case "settings": return <SettingsView />
    case "memory": return <MemoryView />
    case "projects": return <ProjectsView />
    default: return <SessionView />
  }
}

function Layout() {
  const { frame, screen, setScreen } = useShell()
  const nav = useNav()
  const phone = frame === "phone"
  // "palette" and "models" are the session with an overlay open.
  useEffect(() => {
    if (screen === "palette") nav.set({ paletteOpen: true })
    if (screen === "models") nav.set({ pickerOpen: true })
  }, [screen]) // eslint-disable-line react-hooks/exhaustive-deps
  const chat = ["session", "palette", "models", "subagent"].includes(screen)
  const ws = nav.workspaces.find((w) => w.id === nav.ws)
  return (
    <Frame>
      <header className="flex h-12 shrink-0 items-center gap-2 border-b bg-sidebar px-3 pt-[env(safe-area-inset-top)]">
        {phone && <Button size="icon-sm" variant="ghost" aria-label="Open the sidebar" onClick={() => nav.set({ sidebarOpen: true })}><ListIcon /></Button>}
        <Logo />
        <span className="font-heading text-[15px] font-semibold tracking-tight">withnav</span>
        {!phone && chat && ws && <span className="ml-2 min-w-0 truncate text-muted-foreground">{ws.name} <span className="opacity-60">/</span> <span className="text-foreground">{nav.session}{screen === "subagent" && " / @vigie"}</span></span>}
        <div className="ml-auto flex items-center gap-1.5">
          <Popover>
            <PopoverTrigger render={<Button size="sm" variant={nav.waiting.length ? "outline" : "ghost"} aria-label={`${nav.waiting.length} sessions waiting for you`} className={cn(nav.waiting.length && "border-warn/50 text-warn")} />}>
              <BellRingingIcon />{nav.waiting.length > 0 && <span className="num">{nav.waiting.length}</span>}
            </PopoverTrigger>
            <PopoverContent align="end" className="w-80 p-0">
              <div className="border-b px-3 py-2 text-xs font-medium text-muted-foreground">Waiting for you · all workspaces</div>
              <WaitingList compact />
            </PopoverContent>
          </Popover>
          <Button size="sm" variant="outline" aria-label="Command palette" onClick={() => nav.set({ paletteOpen: true })} className="text-muted-foreground">
            <MagnifyingGlassIcon />{!phone && <><span>Search or run</span><Kbd>⌘K</Kbd></>}
          </Button>
          {phone && chat && <Button size="icon-sm" variant="ghost" aria-label="Session details" onClick={() => nav.set({ detailsOpen: true })}><SidebarSimpleIcon className="-scale-x-100" /></Button>}
        </div>
      </header>
      <div className="relative flex min-h-0 flex-1">
        {phone ? (
          nav.sidebarOpen && <Overlay side="left" onClose={() => nav.set({ sidebarOpen: false })}><Sidebar /></Overlay>
        ) : <Sidebar className="w-60 shrink-0 border-r max-[900px]:hidden" />}
        <div className="@container flex min-h-0 min-w-0 flex-1 flex-col">
          <Main />
        </div>
        {chat && !phone && <RightPanel className="w-[22rem] shrink-0 max-[1180px]:hidden" />}
        {chat && phone && nav.detailsOpen && <Overlay side="right" onClose={() => nav.set({ detailsOpen: false })}><RightPanel className="h-full border-l-0" /></Overlay>}
      </div>
    </Frame>
  )
  void setScreen
}

// Inside the phone frame, not a portal: the frame stands for the whole screen.
function Overlay({ side, onClose, children }: { side: "left" | "right"; onClose: () => void; children: ReactNode }) {
  return (
    <div className="absolute inset-0 z-30 flex" onKeyDown={(e) => e.key === "Escape" && onClose()}>
      <button type="button" aria-label="Close" className="absolute inset-0 bg-black/30 animate-in fade-in-0 duration-150" onClick={onClose} />
      <div className={cn("relative z-10 flex h-full w-[85%] flex-col bg-sidebar pt-8 shadow-xl animate-in duration-200 ease-out", side === "left" ? "slide-in-from-left-8" : "ml-auto slide-in-from-right-8")}>
        <Button size="icon-sm" variant="ghost" aria-label="Close the panel" className="absolute top-2 right-2 z-10" onClick={onClose}><XIcon /></Button>
        {children}
      </div>
    </div>
  )
}

function Sidebar({ className }: { className?: string }) {
  const { screen, setScreen } = useShell()
  const nav = useNav()
  const memNeeds = 3 - Object.values(nav.memNeeds).filter(Boolean).length
  const items = [
    { id: "session", label: "Sessions", icon: ChatsCircleIcon, also: ["palette", "models", "subagent"] },
    { id: "memory", label: "Memory", icon: BrainIcon, badge: memNeeds },
    { id: "projects", label: "Projects", icon: FolderSimpleIcon },
    { id: "pipeline", label: "Pipeline", icon: SlidersHorizontalIcon },
    { id: "studio", label: "InstinctFlow", icon: FlowArrowIcon },
    { id: "settings", label: "Settings", icon: GearSixIcon },
  ]
  return (
    <nav aria-label="Sidebar" className={cn("flex min-h-0 flex-col gap-4 overflow-auto bg-sidebar p-2.5", className)}>
      <ul className="flex flex-col gap-0.5">
        {items.map((it) => {
          const on = screen === it.id || it.also?.includes(screen)
          return (
            <li key={it.id}>
              <button type="button" aria-current={on ? "page" : undefined} onClick={() => { setScreen(it.id); nav.set({ sidebarOpen: false }) }}
                className={cn("flex h-8 w-full items-center gap-2.5 rounded-md px-2 text-left text-muted-foreground hover:bg-muted hover:text-foreground", on && "bg-tint text-accent-text hover:bg-tint hover:text-accent-text")}>
                <it.icon className="size-4" weight={on ? "fill" : "regular"} aria-hidden /><span className="flex-1">{it.label}</span>
                {!!it.badge && <span className="num rounded-full bg-tint px-1.5 text-[11px] text-accent-text" aria-label={`${it.badge} need you`}>{it.badge}</span>}
              </button>
            </li>
          )
        })}
      </ul>
      <div className="flex flex-col gap-1">
        <div className="flex items-center px-2 text-[11px] font-medium uppercase tracking-wider text-muted-foreground">Workspaces<Button size="icon-xs" variant="ghost" className="ml-auto" aria-label="Open a folder"><PlusIcon /></Button></div>
        {nav.workspaces.length === 0 && <p className="px-2 text-xs text-muted-foreground">No workspace yet. Open a folder with the button above.</p>}
        {nav.workspaces.map((w) => (
          <details key={w.id} open={w.id === nav.ws || undefined} className="group/ws">
            <summary className="flex cursor-pointer list-none items-center gap-1.5 rounded-md px-2 py-1.5 hover:bg-muted">
              <CaretRightIcon className="size-3 text-muted-foreground transition-transform group-open/ws:rotate-90" aria-hidden />
              <span className="min-w-0 flex-1 truncate font-medium">{w.name}</span>
              {w.mode && <Pill tone="warn">⚠ {w.mode}</Pill>}
              {w.sessions.some((s) => s.state === "waiting") && <span aria-label="a session is waiting" className="size-2 rounded-full bg-warn" />}
              <span className="num text-xs text-muted-foreground">{w.sessions.length}</span>
            </summary>
            <div className="ml-4 flex flex-col gap-0.5 border-l pl-2">
              <div className="truncate px-2 py-0.5 font-mono text-[11px] text-muted-foreground">{w.path} · {w.branch}{w.dirty ? ` ●${w.dirty}` : ""}</div>
              {w.sessions.map((s) => {
                const on = nav.ws === w.id && nav.session === s.id && ["session", "palette", "models"].includes(screen)
                return (
                  <div key={s.id}>
                    <button type="button" aria-current={on ? "true" : undefined} onClick={() => { nav.set({ ws: w.id, session: s.id, sidebarOpen: false }); setScreen("session") }}
                      className={cn("flex w-full flex-col rounded-md px-2 py-1.5 text-left hover:bg-muted", on && "bg-tint hover:bg-tint")}>
                      <span className="flex items-center gap-1.5">
                        <span className="min-w-0 flex-1 truncate">{s.title}</span>
                        {s.muted && <BellSlashIcon className="size-3 text-muted-foreground" aria-label="muted" />}
                        {s.state === "waiting" && <Pill tone="warn" className="h-4 px-1.5 text-[10px]">waiting</Pill>}
                        {s.state === "streaming" && <span className="size-1.5 animate-pulse rounded-full bg-primary" aria-label="streaming" />}
                      </span>
                      <span className="truncate text-[11px] text-muted-foreground">{s.agent} · {s.meta}</span>
                    </button>
                    {s.subs?.map((sub) => (
                      <button key={sub.name} type="button" onClick={() => { nav.set({ ws: w.id, session: s.id, sidebarOpen: false }); setScreen("subagent") }}
                        className={cn("ml-3 flex w-[calc(100%-0.75rem)] items-center gap-1.5 rounded-md px-2 py-1 text-left text-xs hover:bg-muted", screen === "subagent" && on && "bg-tint")}>
                        <span className="text-muted-foreground">└</span><CrewName id={sub.name} plain /><span className={cn("ml-auto", sub.state === "running" ? "text-sub" : "text-muted-foreground")}>{sub.state}</span>
                      </button>
                    ))}
                  </div>
                )
              })}
              <button type="button" className="flex items-center gap-1.5 rounded-md px-2 py-1 text-xs text-muted-foreground hover:bg-muted hover:text-foreground"><PlusIcon className="size-3" /> New session</button>
            </div>
          </details>
        ))}
      </div>
    </nav>
  )
}
