import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ComponentProps, type CSSProperties, type PointerEvent } from "react"
import { ArrowClockwiseIcon, ArrowsOutSimpleIcon, ChatsCircleIcon, CloudSlashIcon, FlowArrowIcon, GearSixIcon, KanbanIcon, SignOutIcon, SquaresFourIcon, SunHorizonIcon, UsersThreeIcon, XIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Badge as Count } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Page, useHashArg, useHashHead } from "../app"
import { Loading } from "../ui"
import { getAdmin } from "./admin-api"
import { FirstRun } from "./admin/first-run"
import { UpdatePill, useUpdateOffer } from "./admin/updates"
import { needsFirstRun } from "./admin/shared"
import { EngineError, listAgentAsks, listPendingCards, listProposals, listTasks, logout, reasonOf, type AgentQuestion, type EngineCard, type EngineTask, type ProposalItem } from "./api"
import { PROPOSAL_ANSWERED } from "./proposal"
import { EngineToday, needsYou } from "./today"
import { listQuestions, type SendAsk } from "../extensions/client"
import { useReminders, useRemindersPolling } from "./reminders"
import { refreshKeptList } from "./kept"
import { EngineWork } from "./work"
import { EngineWorkflows } from "./workflows"
import { EngineConversation } from "./conversation"
import { EnginePersonas } from "./personas"
import { OriginRefused } from "./origin-refused"
import { Brand } from "./mark"
import { Admin } from "./admin"
import { ThemePicker } from "../theme-picker"
import { askSignOut, useAuthenticationOff } from "./no-authentication"
import { BESIDE_MIN_PX, DOCK_MIN_PX, dockWidth, readLayout, setLayout, useLayout, useMedia } from "./layout"
import { besideSlot, keepBeside, promoteSide, sideUsed, threadHref, useChats, useFollowConversation, type Slot } from "./chat-route"
import { OwnPageScreen, useOwnPages } from "./pages"
import { AppsBar } from "../apps/bar"
import { AppsGrid } from "../apps/grid"
import { Badge, useBar } from "../apps/use"
import "./shell.css"

export { PairingPrompt } from "./sign-in"

/**
 * The page's own screens, in the order of the nav. The owner's pages (`page`) have a bar of their own, and on a phone
 * their grid (`apps`). Mail reading is not served by the engine, so it has no tab here.
 */
type EngineScreen = "aujourdhui" | "taches" | "workflows" | "conversation" | "personas" | "administration" | "page" | "apps"
type Item = { id: EngineScreen; label: string; tab: string; icon: typeof SunHorizonIcon }
export const ENGINE_ITEMS: Item[] = [
  { id: "aujourdhui", label: "Aujourd’hui", tab: "Aujourd’hui", icon: SunHorizonIcon },
  { id: "taches", label: "Travail", tab: "Travail", icon: KanbanIcon },
  { id: "workflows", label: "Workflows", tab: "Workflows", icon: FlowArrowIcon },
  { id: "conversation", label: "Conversation", tab: "Chat", icon: ChatsCircleIcon },
  { id: "personas", label: "Personas", tab: "Personas", icon: UsersThreeIcon },
  { id: "administration", label: "Administration", tab: "Admin", icon: GearSixIcon },
]
const useEngineScreen = (): EngineScreen => {
  const head = useHashHead()
  // A page of the owner's own: its address says which (`pages.tsx`).
  if (head === "page" || head === "apps") return head
  return ENGINE_ITEMS.find((i) => i.id === head)?.id ?? "aujourdhui"
}
/** How often the page reads the engine again while it is open: the change stream is not served yet. */
export const POLL_MS = 30_000

/** What shell.css gives the nav as a column and the applications' one, open or folded. */
const SIDE_NAV_PX = 224
const APPS_PX = 208
const APPS_FOLDED_PX = 56

export type Data = { tasks: EngineTask[]; cards: EngineCard[]; asks?: AgentQuestion[]; proposals?: ProposalItem[]; sends?: SendAsk[]; at: Date }
type Load = { status: "loading" } | { status: "ready"; data: Data; error: string | null } | { status: "error"; error: string }

const describe = (e: unknown) => reasonOf(e)

/**
 * The page on the engine host, for a paired browser: the nav on top by default (or left,
 * right, bottom, as the owner places it), the conversation docked opposite it beside every other screen when the owner
 * keeps it on, and on a phone a header and bottom tabs. On the Conversation screen the docked chat stays at the right of
 * the page's own, both at once where each keeps a readable width (chat-route.ts holds which shows what).
 */
export function EngineApp({ onSignedOut }: { onSignedOut: () => void }) {
  const authenticationOff = useAuthenticationOff()
  const screen = useEngineScreen()
  const [load, setLoad] = useState<Load>({ status: "loading" })
  const [busy, setBusy] = useState(false)
  const [waiting, setWaiting] = useState<[number, number]>([0, 0])
  const refresh = useCallback(async () => {
    setBusy(true)
    void refreshKeptList()
    try {
      // A failed read of the agents' questions or of the proposals keeps those read before, and says so: an
      // empty list would say that nothing waits.
      let unread: string | null = null
      const kept = (what: string) => (e: unknown) => {
        if (e instanceof EngineError && e.status === 401) throw e
        unread = `${what}, ${describe(e)}`
        return null
      }
      const [tasks, cards, asks, proposals, sends] = await Promise.all([listTasks(), listPendingCards(),
        listAgentAsks().then((read) => read.asks, kept("demandes des agents")), listProposals().catch(kept("propositions")),
        listQuestions().catch(kept("demandes des apps"))])
      setLoad((l) => {
        const before = l.status === "ready" ? l.data : null
        return { status: "ready", data: { tasks, cards, asks: asks ?? before?.asks ?? [], proposals: proposals ?? before?.proposals ?? [], sends: sends ?? before?.sends ?? [], at: new Date() }, error: unread }
      })
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      // Keep what was read before, and say the last read failed.
      setLoad((l) => (l.status === "ready" ? { ...l, error: describe(e) } : { status: "error", error: describe(e) }))
    } finally { setBusy(false) }
  }, [onSignedOut])
  // Read again on every screen change too: a task the Coordinator just created shows when Tasks opens.
  useEffect(() => {
    void refresh()
    const timer = setInterval(() => void refresh(), POLL_MS)
    const answered = () => void refresh()
    window.addEventListener(PROPOSAL_ANSWERED, answered)
    return () => { clearInterval(timer); window.removeEventListener(PROPOSAL_ANSWERED, answered) }
  }, [refresh, screen])
  // Whether this home can hold a first conversation: read once when the page opens. A home that cannot gets the first-run
  // flow instead of an empty Today or Conversation, and keeps it until the owner opens the Coordinator, even after the
  // steps are done, so the last step is seen. A read that fails (no administration on this home) never shows it.
  const [setup, setSetup] = useState<"checking" | "needed" | "done">("checking")
  useEffect(() => {
    let live = true
    getAdmin().then(
      (state) => { if (live) setSetup(needsFirstRun(state) ? "needed" : "done") },
      (e: unknown) => {
        if (!live) return
        if (e instanceof EngineError && e.status === 401) onSignedOut()
        else setSetup("done")
      },
    )
    return () => { live = false }
  }, [onSignedOut])
  const at = useHashArg().split("?")[0]
  const own = useOwnPages().find((p) => p.id === at)?.label ?? "Page"
  const label = screen === "apps" ? "Apps" : ENGINE_ITEMS.find((i) => i.id === screen)?.label ?? own
  useEffect(() => { document.title = `${label} — Bosco` }, [label])
  const signOut = async () => {
    if (authenticationOff) return askSignOut()
    try { await logout() } catch { /* the cookie may already be gone; the probe decides */ }
    onSignedOut()
  }
  // What waits on the owner: pending cards and the owner's own tasks to do. The rest is the team's or merely expected.
  // Each unread reminder is one thing to read; a timer still to come is not.
  useRemindersPolling(onSignedOut)
  const reminders = useReminders()
  const open = (load.status === "ready" ? needsYou(load.data).length : 0) + reminders.notices.length
  const layout = useLayout()
  const canDock = useMedia("(min-width: 1024px)")
  const beside = canDock && layout.dock
  const fullChat = screen === "conversation"
  // Below 761 px the applications are a tab, not a bar.
  const wide = useMedia("(min-width: 761px)")
  const apps = useBar()
  const hasApps = apps.pages.length > 0
  const appsBar = wide && hasApps ? layout.apps ?? "left" : null
  // Two chats side by side need their readable width each, besides what the nav and the applications take.
  const taken = (layout.nav === "left" || layout.nav === "right" ? SIDE_NAV_PX : 0) + (appsBar === "left" ? (layout.appsFolded ? APPS_FOLDED_PX : APPS_PX) : 0)
  const roomForTwo = useMedia(`(min-width: ${2 * BESIDE_MIN_PX + taken}px)`)
  useFollowConversation()
  useLayoutEffect(() => keepBeside(beside, fullChat), [beside, fullChat])
  const chats = useChats()
  const sideSlot = besideSlot(chats)
  const two = fullChat && beside && roomForTwo && chats.side !== null
  const dockOn = beside && (!fullChat || two)
  // With room for one, which of the two the Conversation screen shows; the page's again whenever its address changes.
  const [asideShown, setAsideShown] = useState(false)
  // Not when the chat beside takes the page's conversation and the two exchange places: what he picked stays in view.
  useEffect(() => setAsideShown(false), [chats.visits, beside, fullChat])
  const visible: Slot[] = fullChat ? (two ? [chats.pageSlot, sideSlot] : [beside && asideShown ? sideSlot : chats.pageSlot]) : beside ? [sideSlot] : []
  // A chat once shown stays while one is kept beside, out of sight, scrolled where it was.
  const seen = useRef(new Set<Slot>())
  if (!beside) seen.current.clear()
  for (const slot of visible) seen.current.add(slot)
  const mounted = ([0, 1] as const).filter((slot) => visible.includes(slot) || (seen.current.has(slot) && (chats.side !== null || slot === chats.pageSlot)))
  // Which of the two places the owner is in: the page's until he touches the other.
  const [inSide, setInSide] = useState(false)
  useEffect(() => setInSide(false), [fullChat])
  const counts = useMemo(() => ([0, 1] as const).map((slot) => (n: number) => setWaiting((w) => (w[slot] === n ? w : (slot === 0 ? [n, w[1]] : [w[0], n])))), [])
  const badges = { open, chatWaiting: visible.length ? mounted.reduce<number>((n, slot) => n + waiting[slot], 0) : 0 }
  const chatHref = threadHref(chats.page)
  const work = load.status === "ready" ? load.data : null
  const reload = () => { void refresh() }
  // A release this host may install, until the owner puts it off with « Plus tard ».
  const offer = useUpdateOffer(onSignedOut)
  const update = offer.version && !offer.deferred ? offer.version : null
  const tools: Tools = { busy, refresh: reload, signOut: () => void signOut(), error: load.status === "ready" ? load.error : null, update }
  const side = layout.nav === "left" || layout.nav === "right"
  if (setup === "checking") return <Page><Loading rows={3} label="Lecture de l’installation" /></Page>
  // Administration stays reachable on a home that needs the flow: the owner may prefer to set it up there.
  if (setup === "needed" && screen !== "administration") return <><RefusedHere /><FirstRun onSignedOut={onSignedOut} onDone={() => setSetup("done")} /></>
  return (
    <div className="wn-shell bg-background text-foreground" data-nav={layout.nav} data-dock={dockOn ? "on" : "off"} data-two={two || undefined} data-section="shell"
      data-apps={appsBar === "left" && layout.appsFolded ? "folded" : appsBar ?? undefined}
      style={layout.dockW ? { "--dock-w": `${layout.dockW}px` } as CSSProperties : undefined}>
      <RefusedHere />
      {side
        ? <SideNav at={layout.nav as "left" | "right"} screen={screen} {...badges} chatHref={chatHref} dock={layout.dock} tools={tools} />
        : <BarNav at={layout.nav as "top" | "bottom"} screen={screen} {...badges} chatHref={chatHref} dock={layout.dock} tools={tools} />}
      {/* Below 761 px the nav is hidden: its refresh and sign-out live here instead. */}
      <header aria-label="En-tête de l’écran étroit" className="wn-narrow flex h-12 shrink-0 items-center gap-1 border-b bg-sidebar px-3 pt-[env(safe-area-inset-top)]">
        <Brand />
        <span className="ml-auto" />
        {update && <UpdatePill version={update} compact />}
        {/* With an « Apps » tab there is no room for Administration's. */}
        {hasApps && <Button variant="ghost" size="sm" className={cn(screen === "administration" && "text-accent-text")} render={<a href="#administration" aria-label="Administration" aria-current={screen === "administration" ? "page" : undefined} />}><GearSixIcon aria-hidden /></Button>}
        <ThemePicker compact side="bottom" />
        <Button variant="ghost" size="sm" onClick={reload} disabled={busy} aria-label="Actualiser">
          <ArrowClockwiseIcon aria-hidden className={cn(busy && "animate-spin motion-reduce:animate-none")} />
        </Button>
        <Button variant="ghost" size="sm" onClick={() => void signOut()} aria-label="Déconnecter ce navigateur"><SignOutIcon aria-hidden /></Button>
      </header>
      {appsBar && <AppsBar bar={apps} place={appsBar} folded={!!layout.appsFolded} at={screen === "page" ? at : ""} />}
      {!fullChat && <main id="contenu" tabIndex={-1} aria-label={label} className="@container relative flex min-h-0 min-w-0 flex-col overflow-auto outline-none">
        <Screen screen={screen} load={load} retry={refresh} onSignedOut={onSignedOut} />
      </main>}
      {mounted.map((slot) => {
        const side = fullChat ? slot !== chats.pageSlot : slot === sideSlot
        const away = !visible.includes(slot)
        return <ChatPane key={slot} slot={slot} side={side} away={away} docked={side && dockOn}
          plain={side && fullChat} two={two} focused={!away && (!two || side === inSide)} onTouch={() => { setInSide(side); if (side) sideUsed() }}
          other={fullChat && beside && !two ? { label: side ? "Conversation de la page" : "Chat à côté", count: waiting[side ? chats.pageSlot : sideSlot], show: () => { setAsideShown(!side); if (!side) sideUsed() } } : null}
          beside={label} work={work} reread={refresh} onSignedOut={onSignedOut} onWaitingChange={counts[slot]} />
      })}
      <nav aria-label="Onglets" className="wn-tabs shrink-0 border-t bg-sidebar pb-[env(safe-area-inset-bottom)]">
        <NavList screen={screen} {...badges} chatHref={chatHref} variant="tabs" />
      </nav>
    </div>
  )
}

/** Over every screen: whatever is being changed, none of it goes through at this address. */
function RefusedHere() {
  return <div className="fixed inset-x-0 top-0 z-50 mx-auto max-w-3xl p-3 empty:hidden [&>*]:bg-background"><OriginRefused /></div>
}

type Tools = { busy: boolean; refresh: () => void; signOut: () => void; error: string | null; update: string | null }
type NavProps = { screen: EngineScreen; open: number; chatWaiting: number; chatHref: string; dock: boolean; tools: Tools }

/** The docked chat's switch: on, the conversation stays beside every other screen. */
function DockToggle({ on, className }: { on: boolean; className?: string }) {
  return (
    <Button variant="outline" size="sm" aria-pressed={on} data-action="dock-toggle" onClick={() => setLayout({ dock: !on })}
      className={cn("wn-dock-toggle", on && "border-primary/45 bg-tint text-accent-text hover:bg-tint", className)}>
      <ChatsCircleIcon aria-hidden /><span>Chat à côté : {on ? "affiché" : "masqué"}</span>
    </Button>
  )
}

/** The nav as a bar, on top (the default) or at the bottom: brand, screens and badges, chat beside, settings. */
function BarNav({ at, screen, open, chatWaiting, chatHref, dock, tools }: NavProps & { at: "top" | "bottom" }) {
  return (
    <nav aria-label="Écrans" data-section="nav-bar" className={cn("wn-nav items-center gap-1 bg-sidebar px-3", at === "top" ? "border-b" : "border-t")}>
      <span className="shrink-0 pr-3 pl-1"><Brand /></span>
      <NavList screen={screen} open={open} chatWaiting={chatWaiting} chatHref={chatHref} variant="bar" />
      <span className="ml-auto" />
      {tools.error && <span role="status" title={`Dernière lecture échouée : ${tools.error}. L’écran montre l’état lu avant.`} className="max-w-48 truncate px-2 text-meta text-destructive">Lecture échouée</span>}
      {tools.update && <UpdatePill version={tools.update} />}
      <DockToggle on={dock} />
      <ThemePicker compact layout side={at === "top" ? "bottom" : "top"} />
      <Button variant="ghost" size="sm" onClick={tools.refresh} disabled={tools.busy} aria-label={tools.busy ? "Actualisation…" : "Actualiser"}>
        <ArrowClockwiseIcon aria-hidden className={cn(tools.busy && "animate-spin motion-reduce:animate-none")} />
      </Button>
      <Button variant="ghost" size="sm" onClick={tools.signOut} aria-label="Déconnecter ce navigateur"><SignOutIcon aria-hidden /></Button>
    </nav>
  )
}

/** The nav as a column, left or right: brand, screens, chat beside and settings at the foot. */
function SideNav({ at, screen, open, chatWaiting, chatHref, dock, tools }: NavProps & { at: "left" | "right" }) {
  return (
    <nav aria-label="Écrans" data-section="nav-side" className={cn("wn-nav flex-col gap-3 overflow-auto bg-sidebar p-2.5", at === "left" ? "border-r" : "border-l")}>
      <div className="px-2 pt-1"><Brand /></div>
      <NavList screen={screen} open={open} chatWaiting={chatWaiting} chatHref={chatHref} variant="side" />
      <div className="mt-auto flex flex-col gap-1 border-t pt-2 text-meta text-muted-foreground">
        {tools.update && <span className="mb-1"><UpdatePill version={tools.update} /></span>}
        <DockToggle on={dock} className="mb-1 w-full justify-start" />
        <ThemePicker layout side={at === "left" ? "right" : "left"} />
        <Button variant="ghost" size="sm" className="w-full justify-start" onClick={tools.refresh} disabled={tools.busy}>
          <ArrowClockwiseIcon aria-hidden className={cn(tools.busy && "animate-spin motion-reduce:animate-none")} />{tools.busy ? "Actualisation…" : "Actualiser"}
        </Button>
        <Button variant="ghost" size="sm" className="w-full justify-start" onClick={tools.signOut}><SignOutIcon aria-hidden />Déconnecter ce navigateur</Button>
        {tools.error && <p role="status" className="m-0 px-2 text-destructive [overflow-wrap:anywhere]">Dernière lecture échouée : {tools.error}. L’écran montre l’état lu avant.</p>}
      </div>
    </nav>
  )
}


function NavList({ screen, open, chatWaiting, chatHref, variant }: Pick<NavProps, "screen" | "open" | "chatWaiting" | "chatHref"> & { variant: "side" | "bar" | "tabs" }) {
  const tabs = variant === "tabs"
  const { pages, total } = useBar()
  // Six tabs fill a phone: with applications, « Apps » takes Administration's place, which moves to the header.
  const withApps = tabs && pages.length > 0
  // A badge stands above its icon, inside its tab: beside it, « 99+ » covered the icon and left a 360 px screen. The
  // words are at 12 px on touch screens too: at 13, six of them left 6 px between each.
  const tab = (on: boolean) => cn("relative flex min-h-15 flex-col items-center justify-center gap-0.5 px-0.5 pt-4 pb-1 text-center text-[12px] leading-tight whitespace-nowrap no-underline", on ? "font-medium text-accent-text" : "text-muted-foreground")
  const entry = (on: boolean) => cn(variant === "bar" ? "flex min-h-9 items-center gap-2 rounded-md px-2.5" : "flex min-h-9 items-center gap-2.5 rounded-md px-2", "text-muted-foreground no-underline hover:bg-muted hover:text-foreground", on && "bg-tint font-medium text-accent-text hover:bg-tint hover:text-accent-text")
  return (
    <ul className={cn("m-0 list-none p-0", tabs ? "flex" : variant === "bar" ? "flex min-w-0 gap-0.5 overflow-x-auto [scrollbar-width:none]" : "flex flex-col gap-0.5")}>
      {(withApps ? ENGINE_ITEMS.slice(0, -1) : ENGINE_ITEMS).map((it) => {
        const on = screen === it.id
        const badge = it.id === "aujourdhui" ? open : it.id === "conversation" ? chatWaiting : 0
        // The Conversation screen opens on the conversation the owner is in, the one the dock shows.
        const href = it.id === "conversation" ? chatHref : `#${it.id}`
        return (
          // Each tab as wide as its word needs: in equal parts, two of six words touched at 360 px.
          <li key={it.id} className={cn(tabs && "flex-auto", variant === "bar" && "shrink-0")}>
            <a href={href} aria-current={on ? "page" : undefined}
              className={tabs ? tab(on) : entry(on)}>
              <it.icon aria-hidden weight={on ? "fill" : "regular"} className={tabs ? "size-5" : "size-4 shrink-0"} />
              {tabs ? (
                <span>{it.tab}{badge > 0 && <span data-badge className="num absolute top-0 left-1/2 -translate-x-1/2 rounded-full bg-primary px-1.5 text-[10px] leading-4 text-primary-foreground"><span aria-hidden>{badge}</span><span className="sr-only">, {badge} pour vous</span></span>}</span>
              ) : <span className={cn(variant === "side" && "flex-1")}>{it.label}</span>}
              {!tabs && badge > 0 && <span className={cn("num rounded-full px-1.5 text-meta", variant === "bar" ? "bg-primary text-[10.5px] leading-4 text-primary-foreground" : "bg-tint text-accent-text")}><span aria-hidden>{badge}</span><span className="sr-only">, {badge} pour vous</span></span>}
            </a>
          </li>
        )
      })}
      {withApps && (
        <li className="flex-auto">
          <a href="#apps" aria-current={screen === "apps" || screen === "page" ? "page" : undefined} className={tab(screen === "apps" || screen === "page")}>
            <SquaresFourIcon aria-hidden weight={screen === "apps" || screen === "page" ? "fill" : "regular"} className="size-5" />
            <span>Apps<Badge n={total} className="absolute top-0 left-1/2 -translate-x-1/2" /></span>
          </a>
        </li>
      )}
    </ul>
  )
}

type PaneProps = {
  slot: Slot; side: boolean; away: boolean; docked: boolean; two: boolean; plain: boolean; focused: boolean; onTouch: () => void
  other: { label: string; count: number; show: () => void } | null
  beside: string; work: Data | null; reread: () => void; onSignedOut: () => void; onWaitingChange: (count: number) => void
}

/**
 * One of the page's two chats, the Conversation screen's component either way. `side`: the one kept beside, on the
 * thread the owner is in there; picking or starting a thread in it never moves the screen shown, and « Plein écran »
 * makes it the Conversation screen's. `docked`: in the column of the frame. `away`: kept but out of sight.
 */
function ChatPane({ slot, side, away, docked, two, plain, focused, onTouch, other, beside, work, reread, onSignedOut, onWaitingChange }: PaneProps) {
  return (
    <ChatContainer docked={docked || away} two={two} inert={away} aria-hidden={away || undefined} onPointerDownCapture={onTouch} onFocusCapture={onTouch}
      aria-label={side ? "Conversation à côté" : "Conversation"} data-section={side ? "chat-dock" : "chat-full"}
      data-chat-pane="" data-away={away || undefined}
      className={cn("min-h-0 min-w-0 flex-col overflow-hidden bg-background", away ? "wn-away flex" : docked ? "wn-dock border-l [[data-nav=right]:not([data-two])>&]:border-r [[data-nav=right]:not([data-two])>&]:border-l-0" : "wn-chat-full flex flex-1 outline-none")}>
      {docked && !away && <DockEdge two={plain} />}
      {side && <div className="flex shrink-0 items-center gap-1.5 border-b bg-sidebar py-1.5 pr-2 pl-3.5 text-meta">
        <ChatsCircleIcon aria-hidden className="size-4" />
        <span className="font-semibold">Chat</span>
        {!plain && <span className="truncate text-muted-foreground">à côté de {beside}</span>}
        <span className="ml-auto" />
        {other && <OtherChat {...other} />}
        <Button variant="ghost" size="sm" data-action="dock-full" onClick={() => { setLayout({ dock: false }); promoteSide() }}>
          <ArrowsOutSimpleIcon aria-hidden /><span>Plein écran</span>
        </Button>
        <Button variant="ghost" size="icon-sm" aria-label="Masquer le chat" data-action="dock-hide" onClick={() => setLayout({ dock: false })}><XIcon aria-hidden /></Button>
      </div>}
      {!side && other && <div className="flex shrink-0 justify-end border-b bg-sidebar px-2 py-1">
        <OtherChat {...other} />
      </div>}
      <EngineConversation slot={slot} docked={side} plain={plain} focused={focused} onSignedOut={onSignedOut} work={work} reread={reread} onWaitingChange={onWaitingChange} />
    </ChatContainer>
  )
}

/** With room for one chat: the way to the other, and what waits there. */
function OtherChat({ label, count, show }: NonNullable<PaneProps["other"]>) {
  return (
    <Button variant="outline" size="sm" data-action="chat-other" onClick={show}>
      {label}{count > 0 && <Count className="num"><span aria-hidden>{count}</span><span className="sr-only">, {count} en attente de vous</span></Count>}
    </Button>
  )
}

/** The frame back at the width kept, or at the stylesheet's. */
const restore = (shell: HTMLElement | null | undefined) => {
  const { dockW } = readLayout()
  if (dockW) shell?.style.setProperty("--dock-w", `${dockW}px`)
  else shell?.style.removeProperty("--dock-w")
}

/**
 * The dock's edge: dragged, moved with the arrow keys, or double-clicked (Enter) for the usual width. The width follows
 * the pointer in the stylesheet's variable alone and is kept once, when it is let go.
 */
function DockEdge({ two }: { two: boolean }) {
  const { nav, dockW } = useLayout()
  const edge = useRef<HTMLDivElement>(null)
  const from = useRef<{ id: number; x: number; width: number } | null>(null)
  // The chat sits on the right, except when the nav does (never beside another chat): pulling its edge away from it
  // widens it.
  const sign = nav === "right" && !two ? 1 : -1
  const pane = () => edge.current?.parentElement?.getBoundingClientRect().width ?? DOCK_MIN_PX
  const frame = () => edge.current?.closest<HTMLElement>(".wn-shell")
  const taken = (part: string) => frame()?.querySelector(part)?.getBoundingClientRect().width ?? 0
  const room = () => (frame()?.clientWidth || window.innerWidth) - (nav === "left" || nav === "right" ? taken(".wn-nav") : 0) - taken('[data-section="apps-column"]')
  const [now, setNow] = useState({ width: dockW ?? DOCK_MIN_PX, max: DOCK_MIN_PX })
  useLayoutEffect(() => {
    const read = () => setNow({ width: Math.round(pane()), max: dockWidth(Infinity, room()) })
    read()
    window.addEventListener("resize", read)
    return () => window.removeEventListener("resize", read)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [nav, dockW])
  // Taken off the screen in the middle of a gesture, the edge leaves the frame at the width kept.
  useLayoutEffect(() => {
    const shell = frame()
    return () => { if (from.current) restore(shell) }
  }, [])
  const keep = (px: number) => setLayout({ dockW: dockWidth(px, room()) })
  const moved = (e: PointerEvent) => from.current!.width + sign * (e.clientX - from.current!.x)
  const drop = (e: PointerEvent, kept: boolean) => {
    if (from.current?.id !== e.pointerId) return
    const width = moved(e), started = from.current
    from.current = null
    delete edge.current!.dataset.dragging
    if (kept && e.clientX !== started.x) return keep(width)
    restore(frame())
  }
  return (
    <div ref={edge} role="separator" tabIndex={0} aria-orientation="vertical" aria-label="Largeur du chat" title="Glissez pour changer la largeur ; double-clic pour la largeur habituelle"
      aria-valuenow={now.width} aria-valuemin={DOCK_MIN_PX} aria-valuemax={now.max} aria-valuetext={`${now.width} pixels`} className="wn-dock-edge" data-action="dock-resize"
      onPointerDown={(e) => {
        if (e.button !== 0 || from.current) return
        e.preventDefault()
        e.currentTarget.focus()
        e.currentTarget.setPointerCapture?.(e.pointerId)
        from.current = { id: e.pointerId, x: e.clientX, width: pane() }
        e.currentTarget.dataset.dragging = ""
      }}
      onPointerMove={(e) => { if (from.current?.id === e.pointerId) frame()?.style.setProperty("--dock-w", `${dockWidth(moved(e), room())}px`) }}
      onPointerUp={(e) => drop(e, true)} onPointerCancel={(e) => drop(e, false)} onLostPointerCapture={(e) => drop(e, false)}
      onDoubleClick={() => setLayout({ dockW: undefined })}
      onKeyDown={(e) => {
        const step = e.key === "ArrowLeft" ? -24 : e.key === "ArrowRight" ? 24 : 0
        if (step) keep(pane() + sign * step)
        else if (e.key === "Home") keep(DOCK_MIN_PX)
        else if (e.key === "End") keep(room() - BESIDE_MIN_PX)
        else if (e.key === "Enter") setLayout({ dockW: undefined })
        else return
        e.preventDefault()
      }} />
  )
}

// Keep the chat subtree intact when it moves between the workspace and the dock. Beside another chat it takes no
// tabindex: under `reading-flow`, a grid item with `-1` leaves all it holds out of the Tab order.
function ChatContainer({ docked, two, ...props }: ComponentProps<"main"> & { docked: boolean; two: boolean }) {
  return <main {...props} id={docked ? undefined : "contenu"} role={docked ? "complementary" : undefined} tabIndex={docked || two ? undefined : -1} />
}

function Screen({ screen, load, retry, onSignedOut }: { screen: EngineScreen; load: Load; retry: () => void; onSignedOut: () => void }) {
  if (screen === "page") return <OwnPageScreen />
  if (screen === "apps") return <AppsGrid />
  if (screen === "personas") return <EnginePersonas onUnauthorized={onSignedOut} />
  if (screen === "administration") return <Admin onSignedOut={onSignedOut} />
  if (screen === "workflows") return <EngineWorkflows onSignedOut={onSignedOut} cards={load.status === "ready" ? load.data.cards : []} />
  if (load.status === "loading") return <Page><Loading rows={4} label="Lecture du moteur" /></Page>
  if (load.status === "error") return (
    <Page>
      <div role="alert" className="flex flex-col items-start gap-3 rounded-xl border border-destructive/50 bg-destructive/6 p-5">
        <CloudSlashIcon aria-hidden className="size-6 text-destructive" />
        <h1 className="m-0 font-heading text-title font-semibold tracking-tight">Moteur illisible</h1>
        <p className="m-0 [overflow-wrap:anywhere]">{load.error}</p>
        <p className="m-0 text-muted-foreground">Rien n’est affiché tant que le moteur n’a pas été lu : cette page ne montre jamais de données inventées.</p>
        <Button onClick={retry}><ArrowClockwiseIcon aria-hidden />Réessayer</Button>
      </div>
    </Page>
  )
  return screen === "taches" ? <EngineWork tasks={load.data.tasks} asks={load.data.asks} at={load.data.at} reread={retry} onSignedOut={onSignedOut} /> : <EngineToday data={load.data} reread={retry} onSignedOut={onSignedOut} />
}
