import { ownerZone, dayOf } from "./owner-zone"
import { useEffect, useState } from "react"
import { HttpError, sessionTitle } from "@withnav/chat"
import { cn } from "cn"
import { Input } from "@/components/ui/input"
import { threadHref, type Thread } from "./chat-route"
import { searchConversations, type FoundConversation, type SearchAnswer } from "./conversation-client"
import { PersonaAvatar, nameOf } from "./persona"

const MIN = 2
const MAX = 200
/** How long the owner's typing rests before a request leaves. */
const REST_MS = 250

type Read = { answer: SearchAnswer | null; error: string | null; busy: boolean }

/** The answer for `query`, asked once the typing rests; the previous one stays until the next arrives. */
function useSearch(query: string, onUnauthorized: () => void): Read {
  const [read, setRead] = useState<Read>({ answer: null, error: null, busy: false })
  useEffect(() => {
    if (query.length < MIN) { setRead({ answer: null, error: null, busy: false }); return }
    const abort = new AbortController()
    setRead((r) => ({ ...r, busy: true }))
    const timer = setTimeout(() => {
      searchConversations(query, onUnauthorized, abort.signal).then(
        (answer) => { if (!abort.signal.aborted) setRead({ answer, error: null, busy: false }) },
        (e) => {
          if (abort.signal.aborted) return
          const error = e instanceof HttpError && e.reason === "malformed" ? "Une recherche compte au plus 8 mots."
            : e instanceof HttpError && e.reason === "search_busy" ? "D’autres recherches sont en cours : réessayez dans un instant." : `La recherche n’a pas abouti : ${e instanceof Error ? e.message : String(e)}`
          setRead({ answer: null, error, busy: false })
        },
      )
    }, REST_MS)
    return () => { clearTimeout(timer); abort.abort() }
  }, [query, onUnauthorized])
  return read
}

const dayFr = (iso: string) => {
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return ""
  const now = new Date()
  if (dayOf(d) === dayOf(now)) return d.toLocaleTimeString("fr-FR", { timeZone: ownerZone(), hour: "2-digit", minute: "2-digit" })
  return d.toLocaleDateString("fr-FR", { timeZone: ownerZone(), day: "numeric", month: "short", ...(d.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }) })
}

/** The conversation at the message found: the owner's by its event, the persona's by its turn. */
const threadOf = (f: FoundConversation): Thread => ({
  persona: f.persona,
  id: f.conversation,
  ...(f.author === "owner" && f.seq !== undefined ? { message: `m:${f.seq}` } : f.author === "persona" && f.turn_id ? { message: `turn:${f.turn_id}` } : {}),
})

/**
 * One field that searches what the owner and every persona said, and the conversations it finds in place of the list
 * while it holds something. `onOpen` opens a result in place (the docked chat); without it a result is a plain link.
 */
export function ConversationSearch({ query, onQuery, selected, onOpen, onUnauthorized }: {
  query: string; onQuery: (query: string) => void; selected: string | null; onOpen?: (thread: Thread) => void; onUnauthorized: () => void
}) {
  const asked = query.trim()
  const { answer, error, busy } = useSearch(asked, onUnauthorized)
  const count = answer?.results.length ?? 0
  return (
    <div role="search" className="flex flex-col gap-1.5">
      <Input type="search" aria-label="Rechercher dans vos conversations" placeholder="Rechercher…" maxLength={MAX} autoComplete="off" className="min-h-10 shrink-0 bg-card"
        value={query} onChange={(e) => onQuery(e.target.value)} />
      {asked && (
        <div role="status" className="flex flex-col gap-1 px-2 text-meta text-muted-foreground">
          {asked.length < MIN ? <p className="m-0">Saisissez au moins {MIN} caractères.</p>
            : error ? <p className="m-0 text-destructive [overflow-wrap:anywhere]">{error}</p>
            : !answer ? <p className="m-0">Recherche…</p>
            : <>
                <p className="m-0">{count === 0 ? "Aucune conversation trouvée." : count === 1 ? "1 conversation trouvée." : `${count} conversations trouvées.`}</p>
                {answer.truncated === "count" && <p className="m-0 text-warn">D’autres conversations correspondent : précisez votre recherche.</p>}
                {answer.truncated === "time" && <p className="m-0 text-warn">La recherche s’est arrêtée avant d’avoir tout lu : des conversations plus anciennes peuvent manquer.</p>}
                {answer.unreadable.length > 0 && <p className="m-0 text-warn">Les conversations avec {answer.unreadable.map(nameOf).join(", ")} n’ont pas pu être lues.</p>}
              </>}
        </div>
      )}
      {asked.length >= MIN && count > 0 && (
        <ul aria-label="Conversations trouvées" aria-busy={busy} className="m-0 flex list-none flex-col gap-0.5 p-0">
          {answer!.results.map((f) => {
            const thread = threadOf(f)
            return (
              <li key={`${f.persona}/${f.conversation}`}>
                <a href={threadHref(thread)} aria-current={f.conversation === selected ? "page" : undefined}
                  // Docked, the thread opens in place; a modified click still opens the Conversation screen.
                  onClick={(e) => { if (onOpen && !e.metaKey && !e.ctrlKey && !e.shiftKey && e.button === 0) { e.preventDefault(); onOpen(thread) } }}
                  className={cn("flex min-h-11 flex-col gap-0.5 rounded-lg px-2 py-1.5 text-foreground no-underline hover:bg-foreground/5", f.conversation === selected && "bg-tint hover:bg-tint")}>
                  <span className="flex items-center gap-1.5 text-meta text-muted-foreground">
                    <PersonaAvatar persona={f.persona} size="sm" className="size-5" />
                    <span className="min-w-0 flex-1 truncate">{nameOf(f.persona)}</span>
                    <time dateTime={f.at}>{dayFr(f.at)}</time>
                  </span>
                  <span className="truncate font-medium">{sessionTitle(f.title, "Conversation sans titre")}</span>
                  {f.author !== "title" && (
                    <span className="line-clamp-3 text-meta text-muted-foreground [overflow-wrap:anywhere]">
                      {f.author === "owner" && "Vous : "}{f.excerpt.before}<mark className="rounded-sm bg-tint font-medium text-foreground">{f.excerpt.match}</mark>{f.excerpt.after}
                    </span>
                  )}
                </a>
              </li>
            )
          })}
        </ul>
      )}
    </div>
  )
}
