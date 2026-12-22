import { useCallback, useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react"
import { SunHorizonIcon, ChatsCircleIcon, KanbanIcon, EnvelopeSimpleIcon, FlowArrowIcon, ArrowClockwiseIcon, FlaskIcon, CloudSlashIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { StoreProvider, useStore } from "./store"
import { Today } from "./screens/today"
import { Conversation } from "./screens/conversation"
import { Tasks } from "./screens/tasks"
import { Mails } from "./screens/mails"
import { Workflows } from "./screens/workflows"
import { Loading } from "./ui"
import { normalize } from "./api"
import { EngineError, exchange, followAuthentication, probe, takePairingCode, type Backend } from "./engine/api"
import { EngineApp, PairingPrompt, POLL_MS } from "./engine/app"
import { UnderNotice } from "./engine/no-authentication"
import { showOidcEndIfConnected, takeOidcEnd } from "./engine/oidc"

export type ScreenId = "aujourdhui" | "conversation" | "taches" | "mails" | "workflows"
type Item = { id: ScreenId; label: string; tab: string; icon: typeof SunHorizonIcon }
export const ITEMS: Item[] = [
  { id: "aujourdhui", label: "Aujourd’hui", tab: "Aujourd’hui", icon: SunHorizonIcon },
  { id: "conversation", label: "Conversation", tab: "Chat", icon: ChatsCircleIcon },
  { id: "taches", label: "Tâches", tab: "Tâches", icon: KanbanIcon },
  { id: "mails", label: "Mails", tab: "Mails", icon: EnvelopeSimpleIcon },
  { id: "workflows", label: "Workflows", tab: "Workflows", icon: FlowArrowIcon },
]

// Hash routes (#mails, #taches…), so a screen survives a reload and the back button works. "#mails/<id>" opens the
// Mails screen on one mail; the id is the server's own, percent-encoded, and is never guessed.
const part = (i: number) => {
  const raw = location.hash.slice(1)
  const cut = raw.indexOf("/")
  const piece = i === 0 ? (cut < 0 ? raw : raw.slice(0, cut)) : (cut < 0 ? "" : raw.slice(cut + 1))
  try { return decodeURIComponent(piece) } catch { return "" }
}
const readHash = (): ScreenId => {
  const h = part(0)
  return (ITEMS.find((i) => i.id === h)?.id ?? "aujourdhui")
}
/** What follows the screen in the hash now ('' when nothing does). */
export const readArg = () => part(1)
/** What follows the screen in the hash ("" when nothing does). */
export const useHashArg = () => useSyncExternalStore(subscribeHash, readArg, () => "")
const subscribeHash = (cb: () => void) => { window.addEventListener("hashchange", cb); return () => window.removeEventListener("hashchange", cb) }
export const useScreen = () => useSyncExternalStore(subscribeHash, readHash, () => "aujourdhui" as ScreenId)
/** The screen part of the hash, unchecked: the engine host's page has screens of its own and checks them itself. */
export const useHashHead = () => useSyncExternalStore(subscribeHash, () => part(0), () => "")
export const go = (id: ScreenId) => { location.hash = id }

/** The pairing code of this page load's link, exchanged once even if the first render runs twice. */
let pairing: Promise<string | null> | null = null
function pairOnce(): Promise<string | null> {
  pairing ??= (async () => {
    const code = takePairingCode()
    if (!code) return null
    try { await exchange(code); return null } catch (e) {
      if (e instanceof EngineError && e.status === 401) return "Ce lien d’appairage est expiré ou a déjà servi. Demandez-en un nouveau."
      if (e instanceof EngineError && e.status === 404) return null
      return `L’appairage a échoué (${e instanceof Error ? e.message : String(e)}).`
    }
  })()
  return pairing
}

/**
 * One page for two servers: the engine host (its /api/v1/session answers, with or without a paired cookie) and the
 * prototype server (no such route, its own /api/state), whose screens stay as they are. Neither proven: an error.
 */
export function App() {
  const [backend, setBackend] = useState<Backend | null>(null)
  const [problem, setProblem] = useState<string | null>(null)
  const [attempt, setAttempt] = useState(0)
  const reconnect = useCallback(() => { setBackend(null); setAttempt((n) => n + 1) }, [])
  useEffect(() => {
    let live = true
    void (async () => {
      takeOidcEnd()
      const refused = await pairOnce()
      const found = await probe()
      if (live && found.kind === "engine" && found.paired) showOidcEndIfConnected()
      if (live) { setProblem(refused); setBackend(found) }
    })()
    return () => { live = false }
  }, [attempt])
  useEffect(() => {
    // A link opened in a tab already on this page only changes the fragment: no reload, so pair from here.
    const onHash = () => {
      if (!location.hash.startsWith("#pair=")) return
      pairing = null
      reconnect()
    }
    window.addEventListener("hashchange", onHash)
    return () => window.removeEventListener("hashchange", onHash)
  }, [reconnect])
  const signedOut = useCallback(() => { setProblem(null); reconnect() }, [reconnect])
  // On its own clock: no change of screen puts it off, and it runs under every screen the engine host can show.
  const prototype = backend?.kind === "prototype"
  useEffect(() => {
    if (prototype) return
    const timer = setInterval(() => void followAuthentication(), POLL_MS)
    return () => clearInterval(timer)
  }, [prototype])
  return <UnderNotice><Served backend={backend} problem={problem} reconnect={reconnect} signedOut={signedOut} /></UnderNotice>
}

function Served({ backend, problem, reconnect, signedOut }: { backend: Backend | null; problem: string | null; reconnect: () => void; signedOut: () => void }) {
  if (backend === null) return <div className="mx-auto max-w-4xl p-4"><Loading rows={3} label="Connexion au serveur" /></div>
  if (backend.kind === "unreachable") return <Unreachable reason={backend.reason} retry={reconnect} />
  if (backend.kind === "prototype") return <StoreProvider initial={normalize(backend.state)}><Layout /></StoreProvider>
  if (!backend.paired) return <PairingPrompt problem={problem} />
  return <EngineApp onSignedOut={signedOut} />
}

/** Neither the engine nor the prototype answered as itself: say so and offer to ask again, never guess a server. */
function Unreachable({ reason, retry }: { reason: string; retry: () => void }) {
  return (
    <Page>
      <div role="alert" className="flex flex-col items-start gap-3 rounded-xl border border-destructive/50 bg-destructive/6 p-5">
        <CloudSlashIcon aria-hidden className="size-6 text-destructive" />
        <h1 className="m-0 font-heading text-title font-semibold tracking-tight">Moteur injoignable</h1>
        <p className="m-0 [overflow-wrap:anywhere]">{reason}</p>
        <p className="m-0 text-muted-foreground">Rien n’est affiché tant que le serveur n’a pas répondu : cette page ne montre jamais de données inventées.</p>
        <Button onClick={retry}><ArrowClockwiseIcon aria-hidden />Réessayer</Button>
      </div>
    </Page>
  )
}

function Layout() {
  const screen = useScreen()
  const main = useRef<HTMLElement>(null)
  const first = useRef(true)
  // A screen change moves focus to the new screen's content, like a page load would, without scrolling twice.
  useEffect(() => {
    if (first.current) { first.current = false; return }
    main.current?.scrollTo({ top: 0 })
    main.current?.focus({ preventScroll: true })
  }, [screen])
  const label = ITEMS.find((i) => i.id === screen)!.label
  useEffect(() => { document.title = `${label} — Assistant WithNav (prototype)` }, [label])
  // One scroll container, the main panel. Both the shell and main are positioned: an absolutely positioned descendant
  // (the many .sr-only labels) otherwise takes the page as its containing block, escapes main's overflow and makes the
  // document itself scroll, a second scrollbar that pushes the banner and the header out of view (owner, 2026-12-10).
  return (
    <div className="relative flex h-dvh overflow-hidden bg-background text-foreground">
      <a href="#contenu" onClick={(e) => { e.preventDefault(); main.current?.focus() }} className="sr-only z-50 rounded-md bg-primary px-3 py-2 text-primary-foreground focus:not-sr-only focus:fixed focus:top-2 focus:left-2">Aller au contenu</a>
      <Sidebar screen={screen} />
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        <NarrowHeader />
        <PrototypeBanner />
        <main id="contenu" ref={main} tabIndex={-1} aria-label={label} className="@container relative flex min-h-0 flex-1 flex-col overflow-auto outline-none">
          <Screen screen={screen} />
        </main>
        <Tabs screen={screen} />
      </div>
    </div>
  )
}

function Screen({ screen }: { screen: ScreenId }) {
  const { load, loadError, refresh, refreshing } = useStore()
  if (load === "loading") return <Page><Loading rows={5} label="Chargement de l’état du serveur" /></Page>
  if (load === "error") return (
    <Page>
      <div role="alert" className="flex flex-col items-start gap-3 rounded-xl border border-destructive/50 bg-destructive/6 p-5">
        <CloudSlashIcon aria-hidden className="size-6 text-destructive" />
        <h1 className="m-0 font-heading text-title font-semibold tracking-tight">État du serveur indisponible</h1>
        <p className="m-0 [overflow-wrap:anywhere]">{loadError}</p>
        <p className="m-0 text-muted-foreground">Rien n’est affiché tant que l’état n’a pas été lu : cette page ne montre jamais de données inventées.</p>
        <Button onClick={() => void refresh()} disabled={refreshing}><ArrowClockwiseIcon aria-hidden />{refreshing ? "Nouvel essai…" : "Réessayer"}</Button>
      </div>
    </Page>
  )
  switch (screen) {
    case "conversation": return <Conversation />
    case "taches": return <Tasks />
    case "mails": return <Mails />
    case "workflows": return <Workflows />
    default: return <Today />
  }
}

export function Page({ children, wide, className }: { children: ReactNode; wide?: boolean; className?: string }) {
  return <div className={cn("mx-auto flex w-full flex-col gap-7 p-4 @3xl:p-6 @5xl:p-8", wide ? "max-w-6xl" : "max-w-4xl", className)}>{children}</div>
}

function Brand() {
  return <span className="flex items-center gap-2"><span className="size-2.5 rounded-full bg-nav" aria-hidden /><span className="font-heading font-semibold">Assistant</span></span>
}

function RefreshButton({ compact }: { compact?: boolean }) {
  const { refresh, refreshing, loadError, load, routes, recheck } = useStore()
  // Route checks that got no clear answer are asked again too (OPTIONS only, and only without a capabilities field).
  const again = () => { void refresh(); const vague = (Object.keys(routes) as (keyof typeof routes)[]).filter((r) => routes[r] === "unknown"); if (vague.length) void recheck(vague) }
  return (
    <div className="flex flex-col gap-1">
      <Button variant="ghost" size="sm" onClick={again} disabled={refreshing} className={cn(!compact && "w-full justify-start")}>
        <ArrowClockwiseIcon aria-hidden className={cn(refreshing && "animate-spin motion-reduce:animate-none")} />{refreshing ? "Actualisation…" : "Actualiser"}
      </Button>
      {load === "ready" && loadError && !compact && <p role="status" className="m-0 px-2 text-meta text-destructive [overflow-wrap:anywhere]">Dernière actualisation échouée : {loadError}. L’écran montre l’état lu avant.</p>}
    </div>
  )
}

function Sidebar({ screen }: { screen: ScreenId }) {
  const { app } = useStore()
  const open = app?.tasks.filter((t) => t.status !== "done").length ?? 0
  return (
    <nav aria-label="Écrans" className="flex w-56 shrink-0 flex-col gap-3 overflow-auto border-r bg-sidebar p-2.5 max-[760px]:hidden">
      <div className="px-2 pt-1"><Brand /></div>
      <ul className="m-0 flex list-none flex-col gap-0.5 p-0">
        {ITEMS.map((it) => {
          const on = screen === it.id
          const badge = it.id === "taches" ? open : 0
          return (
            <li key={it.id}>
              <a href={`#${it.id}`} aria-current={on ? "page" : undefined}
                className={cn("flex min-h-9 items-center gap-2.5 rounded-md px-2 text-muted-foreground no-underline hover:bg-muted hover:text-foreground", on && "bg-tint font-medium text-accent-text hover:bg-tint hover:text-accent-text")}>
                <it.icon className="size-4 shrink-0" weight={on ? "fill" : "regular"} aria-hidden /><span className="flex-1">{it.label}</span>
                {badge > 0 && <span className="num rounded-full bg-tint px-1.5 text-meta text-accent-text"><span aria-hidden>{badge}</span><span className="sr-only">, {badge} ouverte{badge > 1 ? "s" : ""}</span></span>}
              </a>
            </li>
          )
        })}
      </ul>
      <div className="mt-auto flex flex-col gap-2 border-t pt-2 text-meta text-muted-foreground">
        <ModelStatus />
        <RefreshButton />
      </div>
    </nav>
  )
}

function ModelStatus() {
  const { app } = useStore()
  if (!app) return null
  return app.model_configured
    ? <p className="m-0 flex items-center gap-2 px-2"><span aria-hidden className="size-2 rounded-full bg-ok" />Modèle configuré</p>
    : <p className="m-0 flex items-center gap-2 px-2 text-destructive"><span aria-hidden className="size-2 rounded-full bg-destructive" />Aucun modèle configuré</p>
}

function NarrowHeader() {
  return (
    <header className="hidden h-12 shrink-0 items-center gap-2 border-b bg-sidebar px-3 pt-[env(safe-area-inset-top)] max-[760px]:flex">
      <Brand />
      <span className="ml-auto" />
      <RefreshButton compact />
    </header>
  )
}

function PrototypeBanner() {
  const [open, setOpen] = useState(false)
  const { transcript } = useStore()
  return (
    <aside aria-label="Avertissement prototype" className="shrink-0 border-b bg-warn/8 px-4 py-1.5 text-meta max-[760px]:px-3">
      {/* One flowing line: the "Détails" toggle follows the sentence instead of wrapping onto a row of its own on a phone. */}
      <p className="m-0 leading-snug">
        <FlaskIcon aria-hidden className="mr-1.5 inline size-4 -translate-y-px text-warn" /><strong className="text-warn">Prototype.</strong> Actions simulées : rien n’est envoyé, payé ni classé pour de vrai.{" "}
        <button type="button" aria-expanded={open} aria-controls="proto-details" onClick={() => setOpen((o) => !o)}
          className="relative rounded px-1 text-accent-text underline underline-offset-4 after:absolute after:-inset-y-3 after:-inset-x-1 after:content-['']">{open ? "Moins" : "Détails"}</button>
      </p>
      <ul id="proto-details" hidden={!open} className="m-0 mt-1 flex max-h-[35dvh] list-disc flex-col gap-0.5 overflow-y-auto pl-6 text-muted-foreground">
        <li>Boucle locale uniquement, <strong className="text-foreground">sans authentification</strong> : n’exposez pas ce port.</li>
        <li>Notifications et tâches viennent d’outils factices.</li>
        <li>Règles approuvées, mails lus, tâches, notifications et dernière trace sont enregistrés sur disque et rechargés au redémarrage. {transcript.status === "ready"
          ? "La conversation est enregistrée aussi. La proposition en attente ne vit que dans la mémoire du serveur : un redémarrage l’efface."
          : "La proposition en attente ne vit que dans la mémoire du serveur, la conversation que dans cet onglet : un redémarrage ou un rechargement les efface."}</li>
        <li>Le format JSON est temporaire ; ce n’est pas le schéma de production.</li>
      </ul>
    </aside>
  )
}

/** Below 760 px: tabs at the bottom, within thumb reach; every screen stays one tap away. */
function Tabs({ screen }: { screen: ScreenId }) {
  return (
    <nav aria-label="Onglets" className="hidden shrink-0 border-t bg-sidebar pb-[env(safe-area-inset-bottom)] max-[760px]:block">
      <ul className="m-0 flex list-none p-0">
        {ITEMS.map((it) => {
          const on = screen === it.id
          return (
            <li key={it.id} className="flex-1">
              <a href={`#${it.id}`} aria-current={on ? "page" : undefined}
                className={cn("flex min-h-14 flex-col items-center justify-center gap-0.5 px-0.5 text-center text-meta leading-tight no-underline", on ? "font-medium text-accent-text" : "text-muted-foreground")}>
                <it.icon aria-hidden weight={on ? "fill" : "regular"} className="size-5" /><span>{it.tab}</span>
              </a>
            </li>
          )
        })}
      </ul>
    </nav>
  )
}
