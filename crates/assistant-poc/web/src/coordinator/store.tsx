import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import type { Note } from "../store"
import { STREAM_URL, coordinatorApi, coordinatorBusy } from "./api"
import {
  applyOnce, emptyChat, findPermission, markGap, mergeHistory, parseEvent, patchPermission, startTurn,
  type Chat, type CoordinatorEvent, type Item, type PermissionOption, type TurnItem,
} from "./model"

/**
 * The live link to the event stream. "connecting": first attempt. "open": events arrive. "reconnecting": the browser
 * is trying again after a drop. "closed": it gave up (the server refused the stream), so only "Reconnecter" retries.
 */
export type Link = "connecting" | "open" | "reconnecting" | "closed"
export type HistoryState = { status: "loading" | "ready" | "error"; error: string; unreadable: number }

type CoordinatorStore = {
  chat: Chat
  link: Link
  history: HistoryState
  /** Stream messages that were not a known event (bad JSON, a missing field, an unknown type): counted, not shown. */
  unreadableEvents: number
  sending: boolean
  sendError: string | null
  notice: Note | null
  send: (text: string) => Promise<boolean>
  decide: (request_id: string, option: PermissionOption) => Promise<void>
  cancel: () => Promise<void>
  cancelling: boolean
  reconnect: () => void
  reloadHistory: () => Promise<void>
}

const Ctx = createContext<CoordinatorStore | null>(null)
export const useCoordinator = () => useContext(Ctx)!

const TYPES: CoordinatorEvent["type"][] = ["turn.start", "text.delta", "tool.start", "tool.end", "permission.request", "permission.resolved", "proposal", "turn.end"]

export function CoordinatorProvider({ children }: { children: ReactNode }) {
  const [chat, setChat] = useState<Chat>(emptyChat)
  // The ref is the truth between renders: every change goes through update(), so an event and a click arriving in the
  // same frame both apply, in order, and neither overwrites the other.
  const chatRef = useRef(chat)
  const update = useCallback((f: (c: Chat) => Chat) => { chatRef.current = f(chatRef.current); setChat(chatRef.current) }, [])
  const [link, setLink] = useState<Link>("connecting")
  const [history, setHistory] = useState<HistoryState>({ status: "loading", error: "", unreadable: 0 })
  const [unreadableEvents, setUnreadable] = useState(0)
  const [sending, setSending] = useState(false)
  const [sendError, setSendError] = useState<string | null>(null)
  const [notice, setNotice] = useState<Note | null>(null)
  const [cancelling, setCancelling] = useState(false)
  const sendingRef = useRef(false)
  const cancellingRef = useRef(false)
  const inflight = useRef(new Set<string>())
  const seq = useRef(0)
  const [generation, setGeneration] = useState(0)

  const reloadHistory = useCallback(async () => {
    setHistory((h) => ({ ...h, status: h.status === "ready" ? "ready" : "loading", error: "" }))
    const r = await coordinatorApi.history()
    if (r.ok) {
      update((c) => mergeHistory(c, r.value))
      setHistory({ status: "ready", error: "", unreadable: r.value.unreadable })
    } else setHistory((h) => ({ ...h, status: "error", error: r.error }))
  }, [update])

  // The stream opens first, then the history is read: a turn that starts in between is caught live, not lost.
  useEffect(() => {
    let es: EventSource
    try { es = new EventSource(STREAM_URL) } catch { setLink("closed"); return }
    let opened = false
    let dropped = false
    const onEvent = (e: MessageEvent) => {
      const ev = typeof e.data === "string" ? parseEvent(e.data) : null
      if (!ev) { setUnreadable((n) => n + 1); return }
      const before = chatRef.current
      update((c) => applyOnce(c, ev, e.lastEventId ?? ""))
      // A turn that may have missed events is read again from the history once it is over.
      if (ev.type === "turn.end") {
        const t = before.items.find((x): x is TurnItem => x.kind === "assistant" && x.turn_id === ev.turn_id)
        if (!t || t.partial) void reloadHistory()
      }
    }
    es.onopen = () => {
      setLink("open")
      if (opened && dropped) void reloadHistory()
      opened = true
      dropped = false
    }
    es.onerror = () => {
      if (opened && !dropped) { dropped = true; update((c) => markGap(c)) }
      // readyState 2 is CLOSED: the browser stopped retrying (a refused stream, a wrong content type).
      setLink(es.readyState === 2 ? "closed" : opened ? "reconnecting" : "connecting")
    }
    es.onmessage = onEvent
    // A server that names its events ("event: text.delta") reaches these instead of onmessage, never both.
    for (const t of TYPES) es.addEventListener(t, onEvent as EventListener)
    void reloadHistory()
    return () => es.close()
  }, [generation, reloadHistory, update])

  const reconnect = useCallback(() => {
    update((c) => markGap(c))
    setLink("connecting")
    setGeneration((g) => g + 1)
  }, [update])

  const send = useCallback(async (text: string) => {
    if (sendingRef.current) return false
    sendingRef.current = true
    setSending(true)
    setSendError(null)
    const key = `local:${++seq.current}`
    const mine: Item = { kind: "owner", key, text, at: new Date().toISOString(), turn_id: null, status: "sending", note: null }
    update((c) => ({ ...c, items: [...c.items, mine] }))
    const r = await coordinatorApi.send(text)
    sendingRef.current = false
    setSending(false)
    const drop = (c: Chat) => ({ ...c, items: c.items.filter((x) => x.key !== key) })
    if (r.ok) {
      update((c) => startTurn({ ...c, items: c.items.map((x) => (x.key === key && x.kind === "owner" ? { ...x, status: "sent" as const, turn_id: r.value.turn_id } : x)) }, r.value.turn_id))
      return true
    }
    if (coordinatorBusy(r)) {
      // Refused before anything ran: a turn is running, maybe started elsewhere. Its stop button is offered.
      update((c) => ({ ...drop(c), running: c.running ?? { turn_id: null, certain: false } }))
      setSendError(`Message non envoyé : un tour est déjà en cours (${r.error}). Attendez sa fin ou arrêtez-le ; votre message est resté dans le champ.`)
      return false
    }
    if (r.uncertain) {
      update((c) => ({ ...c, items: c.items.map((x) => (x.key === key && x.kind === "owner" ? { ...x, status: "unknown" as const, note: `${r.error} Il n’est pas renvoyé automatiquement, pour ne pas l’envoyer deux fois.` } : x)) }))
      void reloadHistory()
      return true
    }
    update(drop)
    setSendError(`Message non envoyé : ${r.error} Votre message est resté dans le champ.`)
    return false
  }, [reloadHistory, update])

  const decide = useCallback(async (request_id: string, option: PermissionOption) => {
    const b = findPermission(chatRef.current, request_id)
    // Only an explicit click on a pending card sends a choice, once; nothing is ever decided on the owner's behalf.
    if (!b || b.state !== "pending" || !b.options.includes(option) || inflight.current.has(request_id)) return
    inflight.current.add(request_id)
    update((c) => patchPermission(c, request_id, (x) => ({ ...x, state: "sending", chosen: option, error: null })))
    const r = await coordinatorApi.decide(request_id, option)
    inflight.current.delete(request_id)
    update((c) => patchPermission(c, request_id, (x) => {
      if (x.state !== "sending") return x // permission.resolved or turn.end came first: they hold the truth
      if (r.ok) return { ...x, state: "submitted" }
      if (r.uncertain) return { ...x, state: "unknown", error: r.error }
      if (r.status === 404 || r.status === 409) return { ...x, state: "closed", error: `Le serveur n’attend plus ce choix : ${r.error}` }
      return { ...x, state: "pending", chosen: null, error: `Choix non enregistré : ${r.error}` }
    }))
  }, [update])

  const cancel = useCallback(async () => {
    if (cancellingRef.current) return
    cancellingRef.current = true
    setCancelling(true)
    const target = chatRef.current.running?.turn_id ?? null
    const mark = (stopping: boolean) => (c: Chat) => ({ ...c, items: c.items.map((x) => (x.kind === "assistant" && x.turn_id === target && x.status === "running" ? { ...x, stopping } : x)) })
    update(mark(true))
    const r = await coordinatorApi.cancel()
    cancellingRef.current = false
    setCancelling(false)
    if (r.ok) {
      setNotice({ tone: "muted", text: target ? "Arrêt demandé. Le tour s’affichera arrêté quand le serveur le confirmera." : "Arrêt demandé. Cette page ne sait pas quel tour tournait ; la conversation est relue." })
      if (!target) { update((c) => ({ ...c, running: null })); void reloadHistory() }
      return
    }
    update(mark(false))
    setNotice({ tone: "bad", text: r.uncertain ? `Arrêt : résultat inconnu. ${r.error}` : `Arrêt refusé : ${r.error}` })
  }, [reloadHistory, update])

  const value = useMemo<CoordinatorStore>(() => ({
    chat, link, history, unreadableEvents, sending, sendError, notice, send, decide, cancel, cancelling, reconnect, reloadHistory,
  }), [chat, link, history, unreadableEvents, sending, sendError, notice, send, decide, cancel, cancelling, reconnect, reloadHistory])
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>
}
