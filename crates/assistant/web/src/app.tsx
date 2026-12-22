import { useCallback, useEffect, useState, useSyncExternalStore, type ReactNode } from "react"
import { ArrowClockwiseIcon, CloudSlashIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Loading } from "./ui"
import { EngineError, exchange, followAuthentication, probe, takePairingCode, type Backend } from "./engine/api"
import { EngineApp, PairingPrompt, POLL_MS } from "./engine/app"
import { UnderNotice } from "./engine/no-authentication"
import { showOidcEndIfConnected, takeOidcEnd } from "./engine/oidc"

// Hash routes (#travail, #personas/<id>…), so a screen survives a reload and the back button works. What follows the
// screen in the hash is percent-encoded.
const part = (i: number) => {
  const raw = location.hash.slice(1)
  const cut = raw.indexOf("/")
  const piece = i === 0 ? (cut < 0 ? raw : raw.slice(0, cut)) : (cut < 0 ? "" : raw.slice(cut + 1))
  try { return decodeURIComponent(piece) } catch { return "" }
}
const subscribeHash = (cb: () => void) => { window.addEventListener("hashchange", cb); return () => window.removeEventListener("hashchange", cb) }
/** What follows the screen in the hash ("" when nothing does). */
export const useHashArg = () => useSyncExternalStore(subscribeHash, () => part(1), () => "")
/** The screen part of the hash, unchecked: each screen list checks it itself. */
export const useHashHead = () => useSyncExternalStore(subscribeHash, () => part(0), () => "")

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
  // On its own clock: no change of screen puts it off, and it runs under every screen the page can show.
  useEffect(() => {
    const timer = setInterval(() => void followAuthentication(), POLL_MS)
    return () => clearInterval(timer)
  }, [])
  return <UnderNotice><Served backend={backend} problem={problem} reconnect={reconnect} signedOut={signedOut} /></UnderNotice>
}

function Served({ backend, problem, reconnect, signedOut }: { backend: Backend | null; problem: string | null; reconnect: () => void; signedOut: () => void }) {
  if (backend === null) return <div className="mx-auto max-w-4xl p-4"><Loading rows={3} label="Connexion au serveur" /></div>
  if (backend.kind === "unreachable") return <Unreachable reason={backend.reason} retry={reconnect} />
  if (!backend.paired) return <PairingPrompt problem={problem} />
  return <EngineApp onSignedOut={signedOut} />
}

/** The server did not answer as itself: say so and offer to ask again, never guess a server. */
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

export function Page({ children, wide, className }: { children: ReactNode; wide?: boolean; className?: string }) {
  return <div className={cn("mx-auto flex w-full flex-col gap-7 p-4 @3xl:p-6 @5xl:p-8", wide ? "max-w-6xl" : "max-w-4xl", className)}>{children}</div>
}
