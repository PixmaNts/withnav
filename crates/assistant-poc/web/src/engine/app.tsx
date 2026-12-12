import { useCallback, useEffect, useRef, useState, type ReactNode } from "react"
import { ArrowClockwiseIcon, ChatsCircleIcon, CloudSlashIcon, FlowArrowIcon, KanbanIcon, LinkSimpleIcon, SignOutIcon, SunHorizonIcon, UsersThreeIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Page, useHashHead } from "../app"
import { Callout, H1, Loading } from "../ui"
import { EngineError, listPendingCards, listTasks, logout, type EngineCard, type EngineTask } from "./api"
import { EngineToday, needsYou } from "./today"
import { useReminders, useRemindersPolling } from "./reminders"
import { EngineWork } from "./work"
import { EngineWorkflows } from "./workflows"
import { EngineConversation } from "./conversation"
import { EnginePersonas } from "./personas"
import { ThemePicker } from "../theme-picker"

/**
 * The engine host's screens, in the design reference's order. Mail reading is not served by the engine, so it has no
 * tab here; the prototype server keeps its own list.
 */
type EngineScreen = "aujourdhui" | "taches" | "workflows" | "conversation" | "personas"
type Item = { id: EngineScreen; label: string; tab: string; icon: typeof SunHorizonIcon }
export const ENGINE_ITEMS: Item[] = [
  { id: "aujourdhui", label: "Aujourd’hui", tab: "Aujourd’hui", icon: SunHorizonIcon },
  { id: "taches", label: "Travail", tab: "Travail", icon: KanbanIcon },
  { id: "workflows", label: "Workflows", tab: "Workflows", icon: FlowArrowIcon },
  { id: "conversation", label: "Conversation", tab: "Chat", icon: ChatsCircleIcon },
  { id: "personas", label: "Personas", tab: "Personas", icon: UsersThreeIcon },
]
const useEngineScreen = (): EngineScreen => {
  const head = useHashHead()
  return ENGINE_ITEMS.find((i) => i.id === head)?.id ?? "aujourdhui"
}

/** How often the page reads the engine again while it is open: the change stream is not served yet. */
export const POLL_MS = 30_000

export type Data = { tasks: EngineTask[]; cards: EngineCard[]; at: Date }
type Load = { status: "loading" } | { status: "ready"; data: Data; error: string | null } | { status: "error"; error: string }

const describe = (e: unknown) => (e instanceof EngineError ? (e.code ?? e.message) : String(e))

/** The page on the engine host, for a paired browser: Today, Tasks and Workflows from engine data, the rest not wired yet. */
export function EngineApp({ onSignedOut }: { onSignedOut: () => void }) {
  const screen = useEngineScreen()
  const [load, setLoad] = useState<Load>({ status: "loading" })
  const [busy, setBusy] = useState(false)
  const main = useRef<HTMLElement>(null)
  const refresh = useCallback(async () => {
    setBusy(true)
    try {
      const [tasks, cards] = await Promise.all([listTasks(), listPendingCards()])
      setLoad({ status: "ready", data: { tasks, cards, at: new Date() }, error: null })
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
    return () => clearInterval(timer)
  }, [refresh, screen])
  const label = ENGINE_ITEMS.find((i) => i.id === screen)!.label
  useEffect(() => { document.title = `${label} — Assistant WithNav` }, [label])
  const signOut = async () => {
    try { await logout() } catch { /* the cookie may already be gone; the probe decides */ }
    onSignedOut()
  }
  // What waits on the owner: pending cards and the owner's own tasks to do. The rest is the team's or merely expected.
  // Each unread reminder is one thing to read; a timer still to come is not.
  useRemindersPolling(onSignedOut)
  const reminders = useReminders()
  const open = (load.status === "ready" ? needsYou(load.data).length : 0) + reminders.notices.length
  return (
    <div className="relative flex h-dvh overflow-hidden bg-background text-foreground">
      <nav aria-label="Écrans" className="flex w-56 shrink-0 flex-col gap-3 overflow-auto border-r bg-sidebar p-2.5 max-[760px]:hidden">
        <div className="px-2 pt-1"><Brand /></div>
        <NavList screen={screen} open={open} />
        <div className="mt-auto flex flex-col gap-1 border-t pt-2 text-meta text-muted-foreground">
          <ThemePicker />
          <Button variant="ghost" size="sm" className="w-full justify-start" onClick={() => void refresh()} disabled={busy}>
            <ArrowClockwiseIcon aria-hidden className={cn(busy && "animate-spin motion-reduce:animate-none")} />{busy ? "Actualisation…" : "Actualiser"}
          </Button>
          <Button variant="ghost" size="sm" className="w-full justify-start" onClick={() => void signOut()}><SignOutIcon aria-hidden />Déconnecter ce navigateur</Button>
          {load.status === "ready" && load.error && <p role="status" className="m-0 px-2 text-destructive [overflow-wrap:anywhere]">Dernière lecture échouée : {load.error}. L’écran montre l’état lu avant.</p>}
        </div>
      </nav>
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        {/* Below 760 px the sidebar is hidden: its refresh and sign-out live here instead. */}
        <header aria-label="En-tête de l’écran étroit" className="hidden h-12 shrink-0 items-center gap-1 border-b bg-sidebar px-3 pt-[env(safe-area-inset-top)] max-[760px]:flex">
          <Brand />
          <span className="ml-auto" />
          <ThemePicker compact side="bottom" />
          <Button variant="ghost" size="sm" onClick={() => void refresh()} disabled={busy} aria-label="Actualiser">
            <ArrowClockwiseIcon aria-hidden className={cn(busy && "animate-spin motion-reduce:animate-none")} />
          </Button>
          <Button variant="ghost" size="sm" onClick={() => void signOut()} aria-label="Déconnecter ce navigateur"><SignOutIcon aria-hidden /></Button>
        </header>
        <main id="contenu" ref={main} tabIndex={-1} aria-label={label} className="@container relative flex min-h-0 flex-1 flex-col overflow-auto outline-none">
          <Screen screen={screen} load={load} retry={() => void refresh()} onSignedOut={onSignedOut} />
        </main>
        <nav aria-label="Onglets" className="hidden shrink-0 border-t bg-sidebar pb-[env(safe-area-inset-bottom)] max-[760px]:block">
          <NavList screen={screen} open={open} tabs />
        </nav>
      </div>
    </div>
  )
}

function Brand() {
  return <span className="flex items-center gap-2"><span className="size-2.5 rounded-full bg-nav" aria-hidden /><span className="font-heading font-semibold">Assistant</span></span>
}

function NavList({ screen, open, tabs }: { screen: EngineScreen; open: number; tabs?: boolean }) {
  return (
    <ul className={cn("m-0 list-none p-0", tabs ? "flex" : "flex flex-col gap-0.5")}>
      {ENGINE_ITEMS.map((it) => {
        const on = screen === it.id
        const badge = it.id === "aujourdhui" ? open : 0
        return (
          <li key={it.id} className={cn(tabs && "flex-1")}>
            <a href={`#${it.id}`} aria-current={on ? "page" : undefined}
              className={cn(tabs
                ? cn("flex min-h-14 flex-col items-center justify-center gap-0.5 px-0.5 text-center text-meta leading-tight no-underline", on ? "font-medium text-accent-text" : "text-muted-foreground")
                : cn("flex min-h-9 items-center gap-2.5 rounded-md px-2 text-muted-foreground no-underline hover:bg-muted hover:text-foreground", on && "bg-tint font-medium text-accent-text hover:bg-tint hover:text-accent-text"))}>
              <it.icon aria-hidden weight={on ? "fill" : "regular"} className={tabs ? "size-5" : "size-4 shrink-0"} />
              {tabs ? (
                <span className="relative">{it.tab}{badge > 0 && <span className="num absolute -top-6 left-[calc(50%+0.4rem)] rounded-full bg-primary px-1.5 text-[10px] leading-4 text-primary-foreground"><span aria-hidden>{badge}</span><span className="sr-only">, {badge} pour vous</span></span>}</span>
              ) : <span className="flex-1">{it.label}</span>}
              {!tabs && badge > 0 && <span className="num rounded-full bg-tint px-1.5 text-meta text-accent-text"><span aria-hidden>{badge}</span><span className="sr-only">, {badge} pour vous</span></span>}
            </a>
          </li>
        )
      })}
    </ul>
  )
}

function Screen({ screen, load, retry, onSignedOut }: { screen: EngineScreen; load: Load; retry: () => void; onSignedOut: () => void }) {
  if (screen === "conversation") return <EngineConversation onSignedOut={onSignedOut} work={load.status === "ready" ? load.data : null} reread={retry} />
  if (screen === "personas") return <EnginePersonas onUnauthorized={onSignedOut} />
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
  return screen === "taches" ? <EngineWork tasks={load.data.tasks} at={load.data.at} reread={retry} onSignedOut={onSignedOut} /> : <EngineToday data={load.data} reread={retry} onSignedOut={onSignedOut} />
}

/** Unpaired: how to pair, never a way to obtain a code from the page itself. */
export function PairingPrompt({ problem }: { problem: string | null }) {
  const url = location.origin
  useEffect(() => { document.title = "Appairer — Assistant WithNav" }, [])
  return (
    <div className="flex min-h-dvh items-center justify-center bg-background p-4 text-foreground">
      <Page className="max-w-xl">
        <H1 sub="Ce navigateur n’est pas encore appairé avec l’assistant.">Appairer ce navigateur</H1>
        {problem && <Callout tone="bad" title="Appairage refusé"><p className="m-0">{problem}</p></Callout>}
        <ol className="m-0 flex flex-col gap-2 pl-5">
          <li>Sur la machine de l’assistant, lancez :<Code>assistant pair --url {url}</Code></li>
          <li>Ouvrez le lien qu’elle affiche (<LinkSimpleIcon aria-hidden className="inline size-4" /> <code>{url}/#pair=…</code>) dans ce navigateur, dans les cinq minutes.</li>
        </ol>
        <p className="m-0 text-meta text-muted-foreground">Le code ne sert qu’une fois. Aucune page ne peut en créer : seule la ligne de commande de la machine le peut.</p>
      </Page>
    </div>
  )
}

function Code({ children }: { children: ReactNode }) {
  return <pre className="mt-1 mb-0 overflow-x-auto rounded-md bg-muted px-3 py-2 font-mono text-meta"><code>{children}</code></pre>
}
