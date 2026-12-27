import { useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react"
import { Button } from "@/components/ui/button"
import { Callout } from "../ui"
import { openPage } from "./client"

/**
 * The page an extension wrote itself, in a frame that is its own document without any network. It only reads: it is
 * handed the view's data, the theme and the language, and may say four small things back (`hello`, `drawn`, `alive`,
 * `error`); the other half is the helper `extensions/page.rs` puts into the document. Bosco's own display takes its
 * place when its author draws nothing, fails, stops answering, floods or leaves its document.
 */

/** The theme's variables the page may use, as Bosco's own screens do. */
const VARIABLES = ["--background", "--foreground", "--card", "--card-foreground", "--muted", "--muted-foreground", "--border", "--primary", "--primary-foreground", "--destructive", "--chart-1", "--chart-2", "--chart-3", "--chart-4", "--chart-5", "--radius", "--font-sans"]
/** How long a page has to draw, how often it is asked again, and how long it may stay silent. */
export const HELLO_MS = 5_000
export const PING_MS = 2_000
export const SILENT_MS = 6_000
/** More messages than this within one second is no page's ordinary life. */
const FLOOD = 20

const DIALOGS = "dialog[open], [role=dialog], [role=alertdialog]"
/** Whether a dialog of Bosco is open anywhere: the frame is then out of reach. */
function useDialogOpen() {
  const [open, setOpen] = useState(() => !!document.querySelector(DIALOGS))
  useEffect(() => {
    const look = () => setOpen(!!document.querySelector(DIALOGS))
    const watch = new MutationObserver(look)
    watch.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["open", "role"] })
    look()
    return () => watch.disconnect()
  }, [])
  return open
}

/** The theme on Bosco's own root: it changes with his choice and with the system's light or dark. */
function useShownTheme() {
  return useSyncExternalStore(
    (changed) => {
      const watch = new MutationObserver(changed)
      watch.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] })
      return () => watch.disconnect()
    },
    () => document.documentElement.dataset.theme ?? "",
  )
}

const stored = (key: string) => { try { return localStorage.getItem(key) } catch { return null } }
const store = (key: string, value: string | null) => { try { if (value === null) localStorage.removeItem(key); else localStorage.setItem(key, value) } catch { /* private mode */ } }

/**
 * A page that loops freezes the whole tab where the frame shares its process (Firefox, read 2026-12-25; some phones):
 * nothing of Bosco runs then, so the next opening tells. Each open frame has a record of its own, under its page's key,
 * with the time it was last seen running: taken away when it is hidden, closed or left, and stale when it froze.
 */
const frozen = (page: string) => {
  try {
    return Object.keys(localStorage).filter((key) => key.startsWith(`${page}#`) && Date.now() - Number(localStorage.getItem(key)) >= SILENT_MS)
  } catch { return [] }
}
/** What versions never opened again left behind, long after any tab could still hold it. */
const sweep = () => { try { for (const key of Object.keys(localStorage)) if (key.startsWith("assistant.page.open.") && Date.now() - Number(localStorage.getItem(key)) >= 86_400_000) localStorage.removeItem(key) } catch { /* private mode */ } }
/** `crypto.randomUUID` is missing where Bosco is reached without https, as at home. */
const frameName = () => Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) => b.toString(16).padStart(2, "0")).join("")

/** `version` names the page whose data this is; `native` is Bosco's own display of the same reading. */
export function OwnPage({ id, title, view, version, data, native }: { id: string; title: string; view: string; version: number; data: unknown; native: ReactNode }) {
  const always = `assistant.page.native.${id}`
  const opened = `assistant.page.open.${id}/${view}/${version}`
  const [never, setNever] = useState(() => stored(always) !== null)
  const [plain, setPlain] = useState(false)
  const [stale] = useState(() => frozen(opened))
  const [failed, setFailed] = useState<string | null>(stale.length ? "La dernière fois, cette page a été interrompue." : null)
  useEffect(() => { for (const key of stale) store(key, null); sweep() }, [stale])
  const [address, setAddress] = useState<string | null>(null)
  const [round, setRound] = useState(0)
  const framed = !never && !plain && !failed
  useEffect(() => {
    if (!framed) return
    let live = true
    setAddress(null)
    // Written before the frame has its address: nothing of the page has run yet. A tab that can still run these
    // handlers is not frozen.
    const record = `${opened}#${frameName()}`
    const mark = () => store(record, document.visibilityState === "visible" ? String(Date.now()) : null)
    const unmark = () => store(record, null)
    mark()
    const beat = setInterval(mark, PING_MS)
    document.addEventListener("visibilitychange", mark)
    addEventListener("pagehide", unmark)
    openPage(id, view, version).then((a) => { if (live) setAddress(a) }, () => { if (live) setFailed("La page de l’extension n’a pas pu être ouverte.") })
    return () => {
      live = false
      clearInterval(beat)
      document.removeEventListener("visibilitychange", mark)
      removeEventListener("pagehide", unmark)
      unmark()
    }
  }, [framed, id, view, version, round, opened])
  const again = () => { store(always, null); setNever(false); setPlain(false); setFailed(null); setRound((r) => r + 1) }
  return (
    <>
      <section aria-label={`Page de l’extension ${title}`} className="flex min-w-0 flex-col">
        {/* Bosco's words on whose page it is stay in sight however far he scrolls, above the frame and never under it. */}
        <div data-page-header className="sticky top-0 z-10 flex flex-wrap items-center gap-x-3 bg-background py-1">
          <p className="m-0 min-w-0 flex-1 basis-56 text-meta text-muted-foreground [overflow-wrap:anywhere]">Page écrite par l’extension « {title} », version {version}{framed && ". N’y tapez jamais un mot de passe."}</p>
          {framed ? <Button size="sm" variant="ghost" onClick={() => setPlain(true)}>Voir sans mise en page</Button>
            : <Button size="sm" variant="ghost" onClick={again}>Voir avec sa mise en page</Button>}
        </div>
        {failed && <Callout tone="warn">{failed} Voici l’affichage de Bosco.</Callout>}
        {framed && address && <Frame key={address} address={address} title={title} data={data} fail={setFailed} />}
      </section>
      {!never && <Button size="sm" variant="ghost" className="self-start" onClick={() => { store(always, "1"); setNever(true) }}>Toujours sans mise en page</Button>}
      {!framed && native}
    </>
  )
}

function Frame({ address, title, data, fail }: { address: string; title: string; data: unknown; fail: (why: string) => void }) {
  const frame = useRef<HTMLIFrameElement>(null)
  const ready = useRef(false)
  const inert = useDialogOpen()
  const theme = useShownTheme()
  const give = useRef(() => {})
  give.current = () => {
    const style = getComputedStyle(document.documentElement)
    const colours = Object.fromEntries(VARIABLES.map((name) => [name, style.getPropertyValue(name).trim()]).filter(([, value]) => value))
    // The document's origin is opaque: no address names it, and the frame can go nowhere but to Bosco.
    if (ready.current) frame.current?.contentWindow?.postMessage({ bosco: "data", data: data ?? null, theme: colours, dark: theme.endsWith("-dark"), lang: "fr" }, "*")
  }
  const sent = JSON.stringify(data ?? null)
  useEffect(() => { give.current() }, [sent, theme])
  useEffect(() => {
    const element = frame.current
    let loads = 0, since = 0, count = 0, heard = Date.now(), drawn = false, over = false
    const end = (why: string) => { if (!over) { over = true; fail(why) } }
    const hear = (event: MessageEvent) => {
      if (over || !frame.current || event.source !== frame.current.contentWindow) return
      const now = Date.now()
      if (now - since > 1_000) { since = now; count = 0 }
      if (++count > FLOOD) return end("Cette page envoie trop de messages.")
      const said: unknown = event.data
      // `{bosco: kind}` and nothing else: a page only reads, so it has nothing more to say.
      const kind = typeof said === "object" && said !== null && Object.keys(said).length === 1 ? (said as { bosco?: unknown }).bosco : undefined
      if (kind === "error") return end("Cette page a une erreur.")
      if (kind !== "hello" && kind !== "alive" && kind !== "drawn") return end("Cette page envoie ce que Bosco n’attend pas.")
      heard = now
      if (kind === "drawn") drawn = true
      // Once: a document that asks again is not asked for the data twice.
      if (kind === "hello" && !ready.current) { ready.current = true; give.current() }
    }
    const loaded = () => { if (++loads > 1) end("Cette page a essayé d’aller ailleurs.") }
    element?.addEventListener("load", loaded)
    addEventListener("message", hear)
    const started = Date.now()
    const timer = setInterval(() => {
      if (document.visibilityState !== "visible") { heard = Date.now(); return }
      const now = Date.now()
      if (!drawn && now - started >= HELLO_MS) return end(ready.current ? "Cette page n’affiche rien." : "Cette page ne répond pas.")
      if (!ready.current) return
      if (now - heard >= SILENT_MS) return end("Cette page ne répond plus.")
      frame.current?.contentWindow?.postMessage({ bosco: "ping" }, "*")
    }, PING_MS)
    return () => {
      over = true
      clearInterval(timer)
      element?.removeEventListener("load", loaded)
      removeEventListener("message", hear)
    }
  }, [fail])
  return <iframe ref={frame} src={address} title={`Page de l’extension ${title}`} sandbox="allow-scripts" referrerPolicy="no-referrer" inert={inert}
    className="block h-[calc(100dvh-20rem)] min-h-[min(24rem,70dvh)] w-full rounded-xl border-2 border-dashed bg-background" />
}
