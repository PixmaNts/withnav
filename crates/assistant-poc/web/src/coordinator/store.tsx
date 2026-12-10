import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { useStore, type Note } from "../store"
import { STREAM_URL, coordinatorApi, coordinatorBusy } from "./api"
import {
  apply, emptyChat, eventIdOf, findPermission, findProposal, fromSnapshot, markDisconnected, parseEvent, patchPermission, patchProposal,
  startTurn, approvable, type Chat, type Item, type PermissionOption, type TurnItem,
} from "./model"
import { connectSse, type SseMessage, type StreamState } from "./sse"

/**
 * The live link to the event stream. "connecting": first attempt. "open": events arrive. "reconnecting": trying again
 * after a drop, from the last applied id. "closed": it gave up, so only "Reconnecter" retries.
 */
export type Link = StreamState
export type HistoryState = { status: "loading" | "ready" | "error"; error: string; unreadable: number }
/** This tab's own approve or refuse on a proposal, until the server's answer settles it. */
export type ProposalOp = { state: "sending" | "unknown" | "failed"; approve: boolean; note: string }

type CoordinatorStore = {
  chat: Chat
  link: Link
  /** A history reload is under way (start, reconnect after a resync, a turn to re-read). */
  syncing: boolean
  history: HistoryState
  /** Stream messages that were not a known event (bad JSON, a missing field, an unknown type): counted, not shown. */
  unreadableEvents: number
  sending: boolean
  sendError: string | null
  notice: Note | null
  send: (text: string) => Promise<boolean>
  decide: (request_id: string, option: PermissionOption) => Promise<void>
  proposalOps: Record<string, ProposalOp>
  decideProposal: (proposal_id: string, approve: boolean) => Promise<void>
  cancel: () => Promise<void>
  cancelling: boolean
  /** Reads the history again and reopens the stream after its last_event_id. */
  resync: () => Promise<void>
}

const Ctx = createContext<CoordinatorStore | null>(null)
export const useCoordinator = () => useContext(Ctx)!

export function CoordinatorProvider({ children }: { children: ReactNode }) {
  const { refresh } = useStore()
  const [chat, setChat] = useState<Chat>(emptyChat)
  // The ref is the truth between renders: every change goes through update(), so an event and a click arriving in the
  // same frame both apply, in order, and neither overwrites the other.
  const chatRef = useRef(chat)
  const update = useCallback((f: (c: Chat) => Chat) => { chatRef.current = f(chatRef.current); setChat(chatRef.current) }, [])
  const [link, setLink] = useState<Link>("connecting")
  const [syncing, setSyncing] = useState(true)
  const [history, setHistory] = useState<HistoryState>({ status: "loading", error: "", unreadable: 0 })
  const [unreadableEvents, setUnreadable] = useState(0)
  const [sending, setSending] = useState(false)
  const [sendError, setSendError] = useState<string | null>(null)
  const [notice, setNotice] = useState<Note | null>(null)
  const [cancelling, setCancelling] = useState(false)
  const [proposalOps, setProposalOps] = useState<Record<string, ProposalOp>>({})
  const sendingRef = useRef(false)
  const cancellingRef = useRef(false)
  const inflight = useRef(new Set<string>())
  const deciding = useRef(false)
  const seq = useRef(0)
  /** The id of the last event applied; the stream resumes after it and anything at or below it is a repeat. */
  const lastId = useRef<number | null>(null)
  const generation = useRef(0)
  const stop = useRef<(() => void) | null>(null)
  const resyncRef = useRef<() => Promise<void>>(async () => {})

  const onMessage = useCallback((gen: number, m: SseMessage) => {
    if (gen !== generation.current) return
    if (m.event === "resync") { void resyncRef.current(); return }
    const ev = parseEvent(m.data)
    if (!ev) { setUnreadable((n) => n + 1); return }
    if (ev.type === "resync") { void resyncRef.current(); return }
    const n = eventIdOf(m.id)
    if (n !== null && lastId.current !== null && n <= lastId.current) return // replayed or repeated: already applied
    const before = chatRef.current
    update((c) => apply(c, ev))
    if (n !== null) lastId.current = n
    // A turn first seen mid-way (the history couldn't be read) is read again once it is over.
    if (ev.type === "turn.end") {
      const t = before.items.find((x): x is TurnItem => x.kind === "assistant" && x.turn_id === ev.turn_id)
      if (!t || t.partial) void resyncRef.current()
    }
  }, [update])

  /** Snapshot first, then the stream from its last_event_id: the boundary neither loses nor repeats an event. */
  const resync = useCallback(async () => {
    const gen = ++generation.current
    stop.current?.()
    stop.current = null
    setSyncing(true)
    setLink((l) => (l === "open" ? "reconnecting" : l === "closed" ? "connecting" : l))
    update(markDisconnected)
    const r = await coordinatorApi.history()
    if (gen !== generation.current) return
    if (r.ok) {
      update((c) => fromSnapshot(c, r.value))
      // A snapshot without an id resumes from what this page had applied, never from a guess.
      lastId.current = r.value.lastEventId ?? lastId.current
      setHistory({ status: "ready", error: "", unreadable: r.value.unreadable })
    } else setHistory((h) => ({ ...h, status: "error", error: r.error }))
    setSyncing(false)
    stop.current = connectSse({
      url: STREAM_URL,
      lastId: () => (lastId.current === null ? null : String(lastId.current)),
      onMessage: (m) => onMessage(gen, m),
      onState: (s) => {
        if (gen !== generation.current) return
        setLink(s)
        if (s !== "open") update(markDisconnected)
      },
    })
  }, [onMessage, update])
  resyncRef.current = resync

  useEffect(() => {
    void resync()
    return () => { generation.current++; stop.current?.(); stop.current = null }
  }, [resync])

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
      void resync()
      return true
    }
    update(drop)
    setSendError(`Message non envoyé : ${r.error} Votre message est resté dans le champ.`)
    return false
  }, [resync, update])

  const decide = useCallback(async (request_id: string, option: PermissionOption) => {
    const b = findPermission(chatRef.current, request_id)
    // Only an explicit click on a pending card sends a choice, once; nothing is ever decided on the owner's behalf.
    if (!b || b.state !== "pending" || !b.options.includes(option) || inflight.current.has(request_id)) return
    inflight.current.add(request_id)
    update((c) => patchPermission(c, request_id, (x) => ({ ...x, state: "sending", chosen: option, error: null })))
    const r = await coordinatorApi.decide(request_id, option)
    inflight.current.delete(request_id)
    update((c) => patchPermission(c, request_id, (x) => {
      if (x.state === "resolved") return x // permission.resolved came first: it holds the truth
      if (r.ok) return { ...x, state: "submitted", error: null }
      if (r.uncertain) return { ...x, state: "unknown", error: r.error }
      if (r.status === 404 || r.status === 409 || r.status === 410) return { ...x, state: "closed", error: `Le serveur n’attend plus ce choix : ${r.error} Rien n’a été autorisé par ce clic.` }
      return { ...x, state: x.state === "sending" ? "pending" : x.state, chosen: null, error: `Choix non enregistré : ${r.error}` }
    }))
  }, [update])

  const decideProposal = useCallback(async (proposal_id: string, approve: boolean) => {
    const p = findProposal(chatRef.current, proposal_id)
    // Approve only what is shown in full; refuse anything still pending. One decision at a time, never resent.
    if (!p || p.status !== "pending" || (approve && !approvable(p)) || deciding.current) return
    deciding.current = true
    const verb = approve ? "L’approbation" : "Le refus"
    setProposalOps((o) => ({ ...o, [proposal_id]: { state: "sending", approve, note: "" } }))
    const r = await coordinatorApi.decideProposal(p.raw_id, approve)
    deciding.current = false
    if (r.ok) {
      update((c) => patchProposal(c, proposal_id, (b) => ({ ...b, status: approve ? "approved" : "refused" })))
      setProposalOps(({ [proposal_id]: _, ...o }) => o)
      void refresh()
      return
    }
    if (r.uncertain) {
      setProposalOps((o) => ({ ...o, [proposal_id]: { state: "unknown", approve, note: `${verb} a pu être enregistré ou non : ${r.error} Il n’est pas renvoyé, pour ne pas agir deux fois. Le statut est relu sur le serveur.` } }))
      void refresh()
      void resync()
      return
    }
    // 409: superseded or already decided. The saved status says which; it is read again rather than guessed.
    setProposalOps((o) => ({ ...o, [proposal_id]: { state: "failed", approve, note: `${verb} n’a pas été enregistré : ${r.error}${r.status === 409 ? " Statut relu sur le serveur." : ""}` } }))
    if (r.status === 409) void resync()
  }, [refresh, resync, update])

  // A decided status read from the server replaces this tab's note on that proposal; a lost answer on a proposal the
  // server still shows pending keeps its warning (and no button), since the request may still be applied.
  useEffect(() => {
    setProposalOps((o) => {
      let changed = false
      const next = { ...o }
      for (const [k, op] of Object.entries(o)) {
        const p = findProposal(chat, k)
        if (op.state !== "sending" && p && p.status !== "pending") { delete next[k]; changed = true }
      }
      return changed ? next : o
    })
  }, [chat])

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
      if (!target) void resync()
      return
    }
    update(mark(false))
    setNotice({ tone: "bad", text: r.uncertain ? `Arrêt : résultat inconnu. ${r.error}` : `Arrêt refusé : ${r.error}` })
  }, [resync, update])

  const value = useMemo<CoordinatorStore>(() => ({
    chat, link, syncing, history, unreadableEvents, sending, sendError, notice, send, decide, proposalOps, decideProposal, cancel, cancelling, resync,
  }), [chat, link, syncing, history, unreadableEvents, sending, sendError, notice, send, decide, proposalOps, decideProposal, cancel, cancelling, resync])
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>
}
