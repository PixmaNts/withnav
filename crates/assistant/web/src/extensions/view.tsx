import { Component, useCallback, useEffect, useRef, useState, type ReactNode } from "react"
import { ArrowClockwiseIcon, ArrowLeftIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Buttons, DisplayView, type Acts } from "../display/display"
import type { Open, Press, With } from "../display/read"
import { typo } from "../display/values"
import { markSeen } from "../apps/client"
import { createTask } from "../engine/api"
import { Tile } from "../engine/lanes"
import { Callout, Loading } from "../ui"
import { AddTask, Ask, why, type Question } from "./ask"
import { OwnPage } from "./page"
import { openView, picturesOf, pressTool, refreshExtensions, useExtensions, type ExtensionItem, type Pressed, type SendAsk, type ViewShown } from "./client"
import { Send } from "./send"
import { Reason, whenFr } from "./words"

/** `#page/<extension>/<view>`, and after a touch `?<inputs>`: a screen survives a reload and the back button works. */
export function pageHref(id: string, view: string, given: With = {}) {
  const asked = Object.values(given).some((v) => v !== null && v !== undefined)
  return `#page/${id}/${view}${asked ? `?${encodeURIComponent(JSON.stringify(given))}` : ""}`
}

/** One drawing that fails must not take the screen with it: the owner's other things are there. */
export class Guard extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false }
  static getDerivedStateFromError() { return { failed: true } }
  render() { return this.state.failed ? <Callout tone="bad" title="Cette partie n’a pas pu être dessinée">Le reste de l’écran n’est pas touché.</Callout> : this.props.children }
}

type Note = { bad?: boolean; text?: string } & Pick<Pressed, "display" | "sent">
/** A press that waits for his word, with what it was made with. */
type Sending = { ask: SendAsk; call: string; tool: string; values: With; version: number }

/** The age from which a view left open is read again. */
const STALE_MS = 15 * 60_000

/** How many lines a card of Aujourd'hui shows before « Voir les autres »: a digest of thirty flooded it (2026-12-23). */
const ON_TODAY = 6

/** One view of an extension: its last display, what it says when it cannot be read, its buttons and touches. */
export function ViewBox({ of, view, given, page = false }: { of: ExtensionItem; view: string; given: With; page?: boolean }) {
  const [shown, setShown] = useState<ViewShown | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [note, setNote] = useState<Note | null>(null)
  const [question, setQuestion] = useState<Question | null>(null)
  const [task, setTask] = useState<Press["task"]>()
  const [sending, setSending] = useState<Sending | null>(null)
  const [over, setOver] = useState(false)
  const key = JSON.stringify(given)
  const bar = of.views.some((v) => v.name === view && v.place === "bar")
  // A slow reading may end after the one asked later, such as what follows a rendez-vous: only the last one asked counts.
  const reading = useRef(0)
  const load = useCallback(async (again = false) => {
    const mine = ++reading.current
    setBusy(true)
    try {
      const read = await openView(of.id, view, JSON.parse(key) as With, again)
      if (mine !== reading.current) return
      setShown(read)
      setError(null)
    } catch (e) { if (mine === reading.current) setError(why(e)) } finally { if (mine === reading.current) setBusy(false) }
  }, [of.id, view, key])
  // The page of the bar opened on itself: what it calls new is seen once it is drawn under his eyes. An answer that
  // arrives after he left draws nothing.
  const news = page && bar && key === "{}" && shown?.display ? shown.new : undefined
  const install = shown?.install
  useEffect(() => {
    if (!news || !install) return
    const see = () => {
      if (document.visibilityState !== "visible") return
      document.removeEventListener("visibilitychange", see)
      void markSeen(`${of.id}/${view}`, news, install)
    }
    document.addEventListener("visibilitychange", see)
    see()
    return () => document.removeEventListener("visibilitychange", see)
  }, [news, install, of.id, view])
  // A rendez-vous or a workflow that ran changed its data: what is shown is read again.
  const ran = of.meetings?.map((m) => `${m.running} ${m.last_at} ${m.published_at} ${m.waiting}`).join()
  // What a workflow wrote may leave in an address this view asks: such a view waits for his press.
  const held = of.views.some((v) => v.name === view && v.held)
  const [seen, setSeen] = useState(of.written)
  const waiting = held && seen !== of.written
  const auto = held ? undefined : of.written
  const unread = useRef(waiting)
  unread.current = waiting
  // While new data waits for his press, only opening another view reads: not a rendez-vous that ends, nor a new version.
  const opened = useRef<typeof load>(null)
  useEffect(() => {
    if (opened.current === load && unread.current) return
    opened.current = load
    void load()
  }, [load, of.version, auto, ran])
  // Left open since the morning, a card still told the walk of 14 h at 17 h (2026-12-23). A view with a rhythm answers
  // from its last reading when that is recent enough.
  useEffect(() => {
    let read = Date.now()
    const look = () => {
      if (document.visibilityState !== "visible" || Date.now() - read < STALE_MS || unread.current) return
      read = Date.now()
      void load()
    }
    const timer = setInterval(look, 60_000)
    document.addEventListener("visibilitychange", look)
    return () => { clearInterval(timer); document.removeEventListener("visibilitychange", look) }
  }, [load])

  // A dialog that stayed open over a change of version still belongs to the page it was opened from.
  const came = async (done: Pressed, tool: string, values: With, version: number) => {
    setQuestion(null)
    setSending(done.ask ? { ask: done.ask, call: done.call, tool, values, version } : null)
    const answered = done.display ? { display: done.display } : done.said ? { text: done.said } : null
    setNote(done.warn ? { bad: true, text: done.warn } : done.sent ? { sent: done.sent, ...answered } : answered)
    if (!done.ask) await load()
  }
  const call = async (tool: string, values: With, version = shown?.version ?? 0) => came(await pressTool(of.id, tool, values, version), tool, values, version)
  const answer = async ({ call, tool, values, version }: Sending, send: boolean, never: boolean, question: string) => {
    const reply = () => pressTool(of.id, tool, values, version, { call, agree: { question, send, never } })
    if (send) return came(await reply(), tool, values, version)
    // Nothing left and nothing will: the dialog closes whether Bosco hears of it or not, and the question expires.
    setQuestion(null); setSending(null)
    await reply().catch(() => {})
  }
  const press = async (button: Press, about?: string) => {
    setNote(null)
    if (button.task) return setTask(button.task)
    if (button.asks.length) return setQuestion({ tool: button.tool!, label: button.label ?? button.tool!, on: about ?? (key === "{}" || !display?.title ? undefined : typo(`« ${display.title} »`)), fields: button.asks, given: button.with, version: shown?.version })
    try { await call(button.tool!, button.with) } catch (e) {
      setNote({ bad: true, text: why(e) })
      // Another version may be in service: the page he looks at next is the one there is.
      await refreshExtensions(); await load()
    }
  }
  const add = async (offer: NonNullable<Press["task"]>) => {
    await createTask({ title: offer.title, category: of.title.slice(0, 64), ...(offer.due ? { due_at: offer.due } : {}) })
    setTask(undefined)
    setNote({ text: `Ajouté à vos tâches : ${offer.title}` })
  }
  const acts: Acts = { press: (button, about) => void press(button, about), open: (target: Open) => { location.hash = pageHref(of.id, target.view, target.with) } }
  const drop = of.drops[0]
  const display = shown?.display
  // A card with nothing to say is not there; one that could not be read always says so, and one that Bosco has
  // something to say or ask on stays: the button that emptied it took his warning with it (review of 2026-12-24).
  const keep = note?.bad || note?.sent || sending || question || waiting
  if (!page && shown && !display && !shown.error && !error && !keep) return null
  const title = display?.title ?? of.views.find((v) => v.name === view)?.title ?? of.title
  const again = (
    <Button variant="ghost" size="sm" disabled={busy} aria-label={`Actualiser ${title}`} onClick={() => { setNote(null); setSeen(of.written); void load(true) }}>
      <ArrowClockwiseIcon aria-hidden className={cn(busy && "animate-spin motion-reduce:animate-none")} /><span className="@max-md:sr-only">Actualiser</span>
    </Button>
  )
  const said = (
    <>
      {error && <Callout tone="bad" title="Cette page n’a pas pu être lue"><Reason text={error} /></Callout>}
      {shown?.error && <Callout tone="warn" title={display ? `Lecture impossible à l’instant : vous voyez l’état de ${whenFr(shown.at)}` : "Lecture impossible"}><Reason text={shown.error} /></Callout>}
      {note?.sent ? (
        <>
          <p role="status" className="m-0 font-medium [overflow-wrap:anywhere]">{note.sent}</p>
          {(note.display || note.text) && (
            <div role="group" aria-label={`Réponse de l’extension ${of.title}`} className="flex flex-col gap-1.5 rounded-lg border bg-muted/40 p-3">
              <p className="m-0 text-meta text-muted-foreground">Réponse de l’extension {of.title}</p>
              {note.display ? <DisplayView display={note.display} images={picturesOf(note.display)} acts={acts} fold={ON_TODAY} /> : <p className="m-0 whitespace-pre-line [overflow-wrap:anywhere]">{typo(note.text!)}</p>}
            </div>
          )}
        </>
      ) : <>
        {note?.display && <div role="status" className="rounded-lg border bg-muted/40 p-3"><DisplayView display={note.display} images={picturesOf(note.display)} acts={acts} fold={ON_TODAY} /></div>}
        {note?.text && <div role={note.bad ? "alert" : "status"} className={cn("rounded-lg border px-3 py-2 whitespace-pre-line [overflow-wrap:anywhere]", note.bad ? "border-destructive/50 bg-destructive/6" : "border-ok/40 bg-ok/8")}>{note.bad ? <Reason text={note.text} /> : typo(note.text)}</div>}
      </>}
      {waiting && <p role="status" data-new-data className="m-0 flex flex-wrap items-center gap-2 rounded-lg border px-3 py-2">Nouvelles données<Button size="sm" variant="outline" onClick={() => { setSeen(of.written); void load(true) }}>Actualiser</Button></p>}
      {!shown && !error && <Loading rows={2} label="Lecture" />}
    </>
  )
  const drawn = display && display.blocks.length > 0 && <DisplayView bare display={display} images={picturesOf(display)} acts={acts} fold={page ? undefined : ON_TODAY} />
  const boxed = drawn && <div className="@container rounded-xl border bg-card p-4 text-card-foreground @3xl:p-6">{drawn}</div>
  // Only here, on its own page of the bar: never on Aujourd'hui.
  const own = page && of.views.some((v) => v.name === view && v.html)
  // The buttons of the whole view stand with its title: they are what it is for.
  const buttons = display?.do && <Buttons main={page} all={display.do} acts={acts} />
  // A new question draws a new dialog: the box he ticked belongs to the one before.
  const dialog = sending ? <Send key={sending.ask.id} ask={sending.ask} answer={(send, never, question) => answer(sending, send, never, question)}
      close={() => { setSending(null); setNote({ bad: true, text: "Résultat inconnu : la réponse de Bosco s’est perdue. Regardez à l’arrivée avant de recommencer." }) }} />
    : question ? <Ask question={question} close={() => setQuestion(null)} send={(values) => call(question.tool, values, question.version)} />
    : task && <AddTask task={task} close={() => setTask(undefined)} add={() => add(task)} />
  if (!page) return (
    <Tile>
      <section aria-label={title} data-extension={of.id} className="@container flex min-w-0 flex-col gap-4 rounded-xl border bg-card p-4 text-card-foreground">
        <div className="flex items-start gap-2 [&>button]:-my-1.5">
          <div className="min-w-0 flex-1"><h2 className="m-0 font-heading text-lead font-semibold tracking-tight [overflow-wrap:anywhere]">{typo(title)}</h2>{display && <p className="m-0 mt-0.5 [overflow-wrap:anywhere]">{typo(display.summary)}</p>}</div>{again}
        </div>
        {said}{drawn}{buttons}
        <p className="m-0 flex flex-wrap gap-x-3 text-meta text-muted-foreground"><span>Extension {of.title}{shown?.at && ` · lu à ${whenFr(shown.at)}`}</span><a href={pageHref(of.id, of.views.find((v) => v.place === "bar")?.name ?? view)} className="text-accent-text no-underline hover:underline">Ouvrir</a></p>
        {dialog}
      </section>
    </Tile>
  )
  return (
    <div data-extension={of.id} className={cn("@container relative flex min-w-0 flex-col gap-5", over && "rounded-xl outline-2 outline-offset-8 outline-primary outline-dashed")}
      onDragOver={(e) => { if (drop && e.dataTransfer.types.includes("Files")) { e.preventDefault(); setOver(true) } }} onDragLeave={() => setOver(false)}
      onDrop={(e) => { const file = e.dataTransfer.files[0]; setOver(false); if (drop && file) { e.preventDefault(); setQuestion({ tool: drop.name, label: drop.label, about: drop.description, fields: drop.fields, given: {}, file, version: shown?.version }) } }}>
      {key !== "{}" && <a href={pageHref(of.id, view)} onClick={(e) => { if (history.length > 1) { e.preventDefault(); history.back() } }} className="inline-flex min-h-7 items-center gap-1.5 self-start text-accent-text no-underline hover:underline"><ArrowLeftIcon aria-hidden className="size-4" />Retour</a>}
      <header className="flex flex-col gap-1.5">
        <div className="flex items-start gap-2 [&>button]:-my-1"><h1 className="m-0 min-w-0 flex-1 font-heading text-title font-semibold tracking-tight [overflow-wrap:anywhere]">{typo(title)}</h1>{again}</div>
        {display && <p className="m-0 max-w-prose text-lead [overflow-wrap:anywhere]">{typo(display.summary)}</p>}
        <p className="m-0 text-meta text-muted-foreground">Extension, version {of.version}{shown?.at && ` · lu à ${whenFr(shown.at)}`}{drop && " · vous pouvez déposer un fichier sur cette page"}</p>
        {buttons && <div className="mt-1.5">{buttons}</div>}
      </header>
      {said}
      {own && display && shown
        ? <OwnPage key={`${shown.install} ${shown.version}`} id={of.id} title={of.title} view={view} version={shown.version} data={shown.data} native={boxed} />
        : boxed}
      {dialog}
    </div>
  )
}

/** The cards extensions keep on Aujourd'hui, and the extensions that are suspended: a broken one is never silent. */
export function TodayViews() {
  const all = useExtensions() ?? []
  return (
    <>
      {all.filter((e) => e.state === "suspended").map((e) => (
        <Tile key={`${e.id}:suspended`}><Callout tone="warn" title={`L’extension « ${e.title} » est suspendue`}><p className="m-0 [overflow-wrap:anywhere]">{e.reason}</p><a href={`#page/${e.id}`} className="text-accent-text">Voir quoi faire</a></Callout></Tile>
      ))}
      {all.filter((e) => e.state === "active").flatMap((e) => e.views.filter((v) => v.place === "today").map((v) => (
        <Guard key={`${e.id}/${v.name}`}><ViewBox of={e} view={v.name} given={{}} /></Guard>
      )))}
    </>
  )
}
