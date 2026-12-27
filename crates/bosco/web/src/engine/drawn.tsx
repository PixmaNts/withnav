import { createPortal } from "react-dom"
import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react"
import { BookmarkSimpleIcon } from "@phosphor-icons/react"
import type { SessionView } from "@withnav/chat"
import { Button } from "@/components/ui/button"
import { AnswerView } from "../display/display"
import { answerOf, type Answer } from "../display/read"
import type { KeepPlace, KeptDisplay, Rhythm } from "./api"
import { KeepSheet, type Wishes } from "./keep-sheet"
import { typo } from "../display/values"
import { useKept } from "./kept"
import { Proposal } from "./proposal"
import { SecretRequest, type SecretAsked } from "./secret-request"
import { pageHref } from "./pages"
import { nameOf } from "./persona"

/**
 * The answers a conversation drew. Each is the result of a `display` call (crates/bosco/src/displays/tool.rs), read
 * from the conversation's own events, so it shows live, after a reload and after a restart. Only a successful call's
 * result is read, never what the model wrote as its arguments.
 */
type Drawn = { call: string; answer: Answer }
/** A box the persona prepared because the owner said « garde ça » (`display_keep`): what he said, and nothing kept. */
type Prepared = { call: string; of: string; wishes: Wishes }

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)
const str = (v: unknown) => (typeof v === "string" ? v : undefined)

export function drawnIn(view: SessionView): Drawn[] {
  return Object.values(view.tools).flatMap((call) => {
    const answer = call.name === "display" && call.status === "ok" ? answerOf(call.metadata?.display) : undefined
    return answer ? [{ call: call.id, answer }] : []
  })
}

function preparedIn(view: SessionView): Prepared[] {
  return Object.values(view.tools).flatMap((call) => {
    const keep: unknown = call.name === "display_keep" && call.status === "ok" ? call.metadata?.keep : undefined
    if (!isObject(keep) || typeof keep.call !== "string") return []
    const rhythm = isObject(keep.rhythm) && ["hour", "day", "week"].includes(keep.rhythm.every as string)
      ? { every: keep.rhythm.every as Rhythm["every"], at: str(keep.rhythm.at), day: str(keep.rhythm.day) } : undefined
    return [{ call: call.id, of: keep.call, wishes: { name: str(keep.name), place: keep.place === "page" || keep.place === "today" ? keep.place as KeepPlace : undefined, rhythm } }]
  })
}

/** The calls that left a proposal, each with its id. */
export function proposedIn(view: SessionView): { call: string; id: string }[] {
  return Object.values(view.tools).flatMap((call) => {
    const id = call.status === "ok" ? call.metadata?.proposal : undefined
    return typeof id === "string" ? [{ call: call.id, id }] : []
  })
}

/** The secrets a conversation's turns asked for. `request_secret` runs no tool: its question stands for the call. */
export function secretsIn(view: SessionView): SecretAsked[] {
  return view.items.flatMap((item) => item.kind !== "turn" ? [] : item.parts.flatMap((part) => part.type === "question" && part.secret && part.questionCallId
    ? [{ call: part.questionCallId, name: part.secret.name, label: part.secret.label, reason: part.secret.reason,
      state: part.secretNote?.outcome ?? (part.ignored ? "ignored" as const : "waiting" as const) }]
    : []))
}

/** The `ask` still open: the last thing the last turn said, while nothing was written after it. */
export function askedIn(view: SessionView): string | undefined {
  const last = view.items.findLast((item) => item.kind === "turn" || item.kind === "captain")
  const part = last?.kind === "turn" ? last.parts.at(-1) : undefined
  return part?.type === "question" && !part.secret && !part.answer && !part.ignored ? part.text : undefined
}

/** nav writes a picked choice in English, as the model reads it: the owner reads it in French. */
function answeredFr(text: string) {
  const said = /^Answer to ("(?:[^"\\]|\\.)*"): selected option\(s\) offered by the assistant: (\[.*\])(?:\nCaptain's own words: ([\s\S]*))?$/.exec(text)
  if (!said) return text
  const [, question, picked, own] = said
  return `Réponse à « ${JSON.parse(question)} » : ${[...JSON.parse(picked), ...(own ? [own] : [])].join(", ")}`
}

/**
 * `view` for nav's transcript, in which the row of each call shown here names the call instead of its arguments: a row
 * carries the first text of its arguments as its title, and nothing else in it tells one call from another.
 */
export function placed(said: SessionView): SessionView {
  const view = { ...said, items: said.items.map((item) => item.kind === "captain" ? { ...item, text: answeredFr(item.text) } : item) }
  const secrets = secretsIn(view)
  const shown = [...drawnIn(view), ...preparedIn(view), ...proposedIn(view)]
  if (!shown.length && !secrets.length) return view
  const tools = { ...view.tools }
  for (const { call } of shown) tools[call] = { ...tools[call], args: { call } }
  // nav's own card for a secret asks how long and for whom, which Bosco's vault has no use for: a row stands there.
  for (const { call, state } of secrets) tools[call] = { id: call, name: "request_secret", args: { call }, status: state === "waiting" ? "running" : state === "stored" ? "ok" : "denied" }
  const items = !secrets.length ? view.items : view.items.map((item) => item.kind !== "turn" ? item : {
    ...item, parts: item.parts.map((part) => part.type === "question" && part.secret && part.questionCallId ? { type: "tools" as const, calls: [part.questionCallId] } : part),
  })
  return { ...view, tools, items }
}

const slotOf = (call: string) => `drawn-${call}`

/**
 * The drawings, each in the place of its call. The thread lives in a shadow root with nav's stylesheet; a drawing
 * belongs to this page, so it stays outside, as a child of the host, and a slot put in the call's row shows it there
 * with this page's own styles.
 */
export function Drawings({ view, host, persona, conversation, pending }: { view: SessionView; host: RefObject<HTMLDivElement | null>; persona: string; conversation: string; pending?: string }) {
  const drawn = drawnIn(view), prepared = preparedIn(view), proposed = proposedIn(view), secrets = secretsIn(view)
  const wanted = useRef(new Set<string>())
  wanted.current = new Set([...drawn, ...prepared, ...proposed, ...secrets].map((d) => d.call))
  const any = wanted.current.size > 0
  useLayoutEffect(() => {
    const element = host.current
    if (!element || !any) return
    let root: ShadowRoot | null = null
    const thread = () => root?.querySelector(".transcript") ?? null
    // A drawing arrives after nav scrolled to the end of its text, and grows as it is laid out: who was at the end stays there.
    let height = 0
    const follow = () => {
      const box = thread()
      if (!box) return
      if (height && height - box.scrollTop - box.clientHeight < 80) box.scrollTop = box.scrollHeight
      height = box.scrollHeight
    }
    const place = () => {
      root ??= element.shadowRoot
      if (!root) return
      height ||= thread()?.scrollHeight ?? 0
      root.querySelectorAll<HTMLButtonElement>(".tool-row-inline > .tool[title]").forEach((row) => {
        const wrap = row.closest(".tool-wrap")
        if (!wrap || !wanted.current.has(row.title) || wrap.querySelector("slot")) return
        const slot = document.createElement("slot")
        slot.name = slotOf(row.title)
        wrap.append(slot)
      })
      follow()
    }
    place()
    const rows = new MutationObserver(place)
    rows.observe(element.shadowRoot ?? element, { childList: true, subtree: true, attributes: true, attributeFilter: ["title"] })
    const sizes = new ResizeObserver(follow)
    for (const child of element.children) sizes.observe(child)
    return () => { rows.disconnect(); sizes.disconnect() }
  })
  const [keeping, setKeeping] = useState<{ call: string; wishes: Wishes } | null>(null)
  useEffect(() => setKeeping(null), [conversation])
  const { kept } = useKept()
  const copies = (call: string) => kept.filter((k) => k.source.persona === persona && k.source.conversation === conversation && k.source.call === call)
  return (
    <>
      {drawn.map(({ call, answer }) => (
        <div key={call} slot={slotOf(call)} className="my-1 flex min-w-0 flex-col gap-2 text-body text-foreground">
          <article aria-label={`Affichage : ${answer.display.title}`} className="min-w-0 rounded-xl border bg-card p-4 text-card-foreground">
            <AnswerView answer={answer} named={nameOf(answer.author)} />
          </article>
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
            <Button size="sm" variant="outline" data-action="keep" onClick={() => setKeeping({ call, wishes: {} })}><BookmarkSimpleIcon aria-hidden />Garde ça</Button>
            {copies(call).map((k) => <KeptLink key={k.id} kept={k} />)}
          </div>
        </div>
      ))}
      {prepared.map(({ call, of, wishes }) => {
        return (
          <div key={call} slot={slotOf(call)} className="my-1 flex min-w-0 flex-wrap items-center gap-x-3 gap-y-2 rounded-xl border bg-card p-3 text-body text-card-foreground">
            <span className="min-w-0 flex-[1_1_14rem] [overflow-wrap:anywhere]">Garder {wishes.name ? typo(`« ${wishes.name} »`) : "cette réponse"} ? Rien n’est gardé avant votre choix.</span>
            <Button size="sm" data-action="keep-prepared" onClick={() => setKeeping({ call: of, wishes })}><BookmarkSimpleIcon aria-hidden />Choisir et garder</Button>
          </div>
        )
      })}
      {proposed.map(({ call, id }) => (
        <div key={call} slot={slotOf(call)} className="my-1 min-w-0 text-body text-foreground"><Proposal id={id} pending={pending} /></div>
      ))}
      {secrets.map((asked) => (
        <div key={asked.call} slot={slotOf(asked.call)} className="my-1 min-w-0 text-body text-foreground"><SecretRequest persona={persona} conversation={conversation} asked={asked} /></div>
      ))}
      {/* Not among the host's children, which show only where the thread has a slot for them. */}
      {keeping && createPortal(<KeepSheet key={`${conversation}:${keeping.call}`} source={{ persona, conversation, call: keeping.call }} wishes={keeping.wishes} onClose={() => setKeeping(null)} />, document.body)}
    </>
  )
}

/** Where an answer was kept. */
const KeptLink = ({ kept }: { kept: KeptDisplay }) => (
  <a href={kept.place === "page" ? pageHref(kept.id) : "#aujourdhui"} className="inline-flex min-h-6 items-center text-meta text-accent-text underline-offset-4 hover:underline pointer-coarse:min-h-11">
    {typo(`Gardée ${kept.place === "page" ? "sur sa page" : "sur Aujourd’hui"} : « ${kept.name} »`)}
  </a>
)
