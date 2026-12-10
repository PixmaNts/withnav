import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { api, conflictOf, probe, type Operation, type Support, type Answer, type AppState, type AskFailure, type ConversationLine, type Digest, type DigestFailure, type Json, type Proposal, type Workflow } from "./api"

export type Tone = "ok" | "bad" | "info" | "muted"
export type Note = { text: string; tone: Tone }

/** Kept by this tab only: the server stores no conversation, so a reload starts it again. */
export type Msg = { id: number; who: "owner" | "assistant" | "system"; text: string; tone?: Tone; proposal?: number }

/**
 * The card for one proposal.
 * - "replaced": a later request got an HTTP answer, and the server empties its pending slot on every request it
 *   handles, even a failing one.
 * - "gone": the server answered 409; it no longer holds this proposal.
 * - "uncertain": a later request got no answer, so the server may still hold this one, or a newer one this page never
 *   received. It can't be approved from here; the next request refines whatever the server holds.
 * - "unknown": an approve or refuse got no answer; it may or may not have been recorded, so it is never retried.
 */
export type Card = {
  proposal: Proposal
  state: "pending" | "sending" | "approved" | "refused" | "replaced" | "gone" | "uncertain" | "unknown"
  note?: string
}

type Activity = { busy: boolean; note: Note | null }

/**
 * Routes a newer server adds. When the state carries a capabilities list, it alone decides and no OPTIONS request is
 * sent; an empty list means none. Without that field, each route is checked with OPTIONS, which never runs a handler:
 * no decision, question or model call is sent to find out. A control shows only after a "yes". An inconclusive check
 * ("unknown") keeps the control hidden and the screen offers to check again. A 404 or 405 without a handler's {error}
 * body on the owner's own click still hides that route's control; a handler's own 404, a 5xx or a lost answer stays a
 * visible error.
 */
export type Route = "done" | "reopen" | "enable" | "disable" | "ask" | "conversation"
const PROBES: Record<Route, { path: string; method: "GET" | "POST"; capability: string }> = {
  // Any id matches the route pattern; OPTIONS never reaches the handler, so no task or workflow is touched.
  done: { path: "/api/tasks/_/done", method: "POST", capability: "task_actions" },
  reopen: { path: "/api/tasks/_/reopen", method: "POST", capability: "task_actions" },
  enable: { path: "/api/workflows/_/enable", method: "POST", capability: "workflow_toggle" },
  disable: { path: "/api/workflows/_/disable", method: "POST", capability: "workflow_toggle" },
  ask: { path: "/api/ask", method: "POST", capability: "ask" },
  conversation: { path: "/api/conversation", method: "GET", capability: "conversation" },
}
const ROUTES = Object.keys(PROBES) as Route[]
export type Routes = Record<Route, Support | "checking">

/**
 * The saved transcript, read with a GET once the server is known to keep one. "unavailable": it keeps none (no
 * capability, or its route is absent), so the conversation lives in this tab only, as before. "unverified": the
 * OPTIONS check was inconclusive. "error": the read answered with another failure or not at all.
 */
export type Transcript = { status: "loading" | "ready" | "unavailable" | "unverified" | "error"; lines: ConversationLine[]; error: string }

/** The latest question asked from this tab; kept here so it survives a change of screen, never saved. */
export type AskView = { busy: boolean; question: string; result: { ok: true; value: Answer } | AskFailure | null; conflict: string | null }

/** The latest digest asked from this tab; kept here so it survives a change of screen, never saved. */
export type DigestView = { busy: boolean; result: { ok: true; value: Digest; at: number } | (DigestFailure & { at: number }) | null; conflict: string | null }

type Store = {
  app: AppState | null
  load: "loading" | "ready" | "error"
  loadError: string
  refreshing: boolean
  refresh: () => Promise<AppState | null>
  messages: Msg[]
  cards: Record<number, Card>
  current: number | null
  /** True after a lost answer: the server may hold a pending proposal this page can't show. */
  serverMayHold: boolean
  proposing: boolean
  /** A decision is on its way: no follow-up may start, or the server could see them in either order. */
  deciding: boolean
  propose: (message: string) => Promise<boolean>
  decide: (id: number, approve: boolean) => Promise<void>
  approvedHere: { name: string; kind: string } | null
  mail: Activity & { read: boolean }
  readMail: (days: number, limit: number) => Promise<void>
  /** target: the workflow replayed alone, or null for all of them. */
  replay: Activity & { target: string | null }
  runReplay: (workflowId?: string) => Promise<void>
  missing: Partial<Record<Route, true>>
  /** What the OPTIONS check found; use has() to decide whether to show a control. */
  routes: Routes
  has: (route: Route) => boolean
  recheck: (routes: Route[]) => Promise<void>
  taskOps: Record<string, Activity>
  setTask: (id: string, done: boolean) => Promise<void>
  workflowOps: Record<string, Activity>
  setWorkflow: (id: string, enabled: boolean) => Promise<void>
  transcript: Transcript
  loadTranscript: () => Promise<void>
  ask: AskView
  runAsk: (question: string) => Promise<void>
  event: Activity
  runEvent: (kind: string, payload: { [key: string]: Json }) => Promise<boolean>
  digest: DigestView
  runDigest: () => Promise<void>
  /**
   * True while the server says this operation is running for another request (another tab, a script). Read from the
   * state's optional busy field; the state is read again every few seconds while it is true, and a failed read stops
   * trusting it, so a button is never left disabled on an old answer.
   */
  serverBusy: (op: Operation) => boolean
}

/** How often the state is read again while the server reports a running operation. */
export const BUSY_POLL_MS = 2500

const Ctx = createContext<Store | null>(null)
export const useStore = () => useContext(Ctx)!

const s = (n: number) => (n > 1 ? "s" : "")
const same = (a: Workflow, b: Workflow) => JSON.stringify(a) === JSON.stringify(b)

/** `initial`: the state already read when the page chose this server; the first read is then skipped. */
export function StoreProvider({ children, initial }: { children: ReactNode; initial?: AppState }) {
  const [app, setApp] = useState<AppState | null>(initial ?? null)
  const [load, setLoad] = useState<Store["load"]>(initial ? "ready" : "loading")
  const [loadError, setLoadError] = useState("")
  const [refreshing, setRefreshing] = useState(false)
  const [messages, setMessages] = useState<Msg[]>([])
  const [cards, setCards] = useState<Record<number, Card>>({})
  const [current, setCurrent] = useState<number | null>(null)
  const [serverMayHold, setServerMayHold] = useState(false)
  const [proposing, setProposing] = useState(false)
  const [approvedHere, setApprovedHere] = useState<Store["approvedHere"]>(null)
  const [mail, setMail] = useState<Store["mail"]>({ busy: false, note: null, read: false })
  const [replay, setReplay] = useState<Store["replay"]>({ busy: false, note: null, target: null })
  const [missing, setMissing] = useState<Store["missing"]>({})
  // OPTIONS results, used only while the state has no capabilities field.
  const [probed, setProbed] = useState<Routes>(() => Object.fromEntries(ROUTES.map((r) => [r, "checking"])) as Routes)
  const [taskOps, setTaskOps] = useState<Record<string, Activity>>({})
  const [workflowOps, setWorkflowOps] = useState<Record<string, Activity>>({})
  const [transcript, setTranscript] = useState<Transcript>({ status: "loading", lines: [], error: "" })
  const transcriptRef = useRef<Transcript["status"]>("loading")
  transcriptRef.current = transcript.status
  const [ask, setAsk] = useState<AskView>({ busy: false, question: "", result: null, conflict: null })
  const busyItems = useRef(new Set<string>())
  const askRef = useRef(false)
  const [event, setEvent] = useState<Activity>({ busy: false, note: null })
  const [digest, setDigest] = useState<DigestView>({ busy: false, result: null, conflict: null })
  const digestRef = useRef(false)
  const seq = useRef(0)
  // Refs hold the truth between awaits: two clicks in one frame must not both pass the guards.
  const currentRef = useRef<number | null>(null)
  const proposingRef = useRef(false)
  const decidingRef = useRef(false)
  const cardsRef = useRef(cards)
  const mailCountRef = useRef(0)
  mailCountRef.current = app?.mails.length ?? 0
  currentRef.current = current
  cardsRef.current = cards
  const deciding = Object.values(cards).some((c) => c.state === "sending")

  // The id is taken now, not inside the updater, so the caller can name the message it just added.
  const say = useCallback((m: Omit<Msg, "id">) => { const id = ++seq.current; setMessages((l) => [...l, { ...m, id }]); return id }, [])
  const patchCard = (id: number, p: Partial<Card>) => setCards((c) => (c[id] ? { ...c, [id]: { ...c[id], ...p } } : c))

  const refresh = useCallback(async () => {
    setRefreshing(true)
    const r = await api.state()
    setRefreshing(false)
    if (r.ok) { setApp(r.value); setLoad("ready"); setLoadError(""); return r.value }
    setLoadError(r.error)
    setLoad((l) => (l === "ready" ? "ready" : "error"))
    return null
  }, [])
  const first = useRef(initial !== undefined)
  useEffect(() => {
    if (first.current) { first.current = false; return }
    void refresh()
  }, [refresh])

  // The state whose busy field could not be confirmed by a later read: it no longer disables anything.
  const [staleBusy, setStaleBusy] = useState<AppState | null>(null)
  const busyNow = !!app?.busy && app !== staleBusy && Object.values(app.busy).some((v) => v === true)
  useEffect(() => {
    if (!busyNow || !app) return
    let live = true
    const timer = setTimeout(async () => {
      const r = await api.state()
      if (!live) return
      if (r.ok) setApp(r.value)
      else setStaleBusy(app)
    }, BUSY_POLL_MS)
    return () => { live = false; clearTimeout(timer) }
  }, [busyNow, app])
  const serverBusy = useCallback((op: Operation) => !!app && app !== staleBusy && app.busy?.[op] === true, [app, staleBusy])
  /**
   * A busy 409 says the operation runs for another request: shown at once as busy, and the polling above reads the
   * state again until the server says it ended. A poll answer that arrives after a newer state is dropped (the effect
   * is cleaned up on every change of app), so it never replaces a fresher answer.
   */
  const markBusy = useCallback((op: Operation) => {
    setApp((a) => (a ? { ...a, busy: { ...(a.busy ?? {}), [op]: true } } : a))
  }, [])

  const caps = app?.capabilities
  // undefined: the state isn't read yet; null: no capabilities field, so OPTIONS decides.
  const routes = useMemo<Routes>(() => (caps === undefined ? probed
    : caps === null ? probed
      : Object.fromEntries(ROUTES.map((r) => [r, caps.includes(PROBES[r].capability) ? "yes" : "no"])) as Routes), [caps, probed])
  const fallback = caps === null
  const fallbackRef = useRef(fallback)
  fallbackRef.current = fallback
  const checkRoutes = useCallback(async (list: Route[]) => {
    setProbed((r) => ({ ...r, ...Object.fromEntries(list.map((x) => [x, "checking"])) }))
    const found = await Promise.all(list.map(async (x) => [x, await probe(PROBES[x].path, PROBES[x].method)] as const))
    setProbed((r) => ({ ...r, ...Object.fromEntries(found) }))
  }, [])
  // Checked once the state is read and only if it has no capabilities field; never when it does.
  const probedOnce = useRef(false)
  useEffect(() => {
    if (!fallback || probedOnce.current) return
    probedOnce.current = true
    void checkRoutes(ROUTES)
  }, [fallback, checkRoutes])
  const has = useCallback((route: Route) => !missing[route] && routes[route] === "yes", [missing, routes])
  /** Asks OPTIONS again for routes whose check was not conclusive; never sends the action, and never with capabilities. */
  const recheck = useCallback(async (list: Route[]) => { if (fallbackRef.current) await checkRoutes(list) }, [checkRoutes])

  const propose = useCallback(async (message: string) => {
    // Until the saved conversation is read, a new message could be counted twice: once in it, once in this tab.
    if (proposingRef.current || decidingRef.current || transcriptRef.current === "loading") return false
    proposingRef.current = true
    const before = currentRef.current
    setCurrent(null)
    const mine = say({ who: "owner", text: message })
    setProposing(true)
    const r = await api.propose(message)
    proposingRef.current = false
    setProposing(false)
    const busy = !r.ok ? conflictOf(r) : null
    if (!r.ok && busy) {
      // Refused before anything ran: the pending proposal, if any, is untouched and still approvable, and the server
      // did not record the message. It leaves the log and stays in the composer.
      setCurrent(before)
      setMessages((l) => l.filter((m) => m.id !== mine))
      markBusy(busy)
      say({ who: "system", tone: "bad", text: `Demande non envoyée : ${r.error} Votre message est resté dans le champ.` })
      return false
    }
    if (r.ok || !r.uncertain) {
      // An HTTP answer means the handler ran, and it always empties the pending slot first.
      setCards((c) => Object.fromEntries(Object.entries(c).map(([k, v]) => [k, v.state === "pending" || v.state === "uncertain"
        ? { ...v, state: "replaced" as const, note: undefined } : v])))
      setServerMayHold(false)
    }
    if (!r.ok) {
      if (r.uncertain) {
        if (before !== null) setCards((c) => (c[before]?.state === "pending" ? { ...c, [before]: { ...c[before], state: "uncertain" } } : c))
        setServerMayHold(true)
        say({ who: "system", tone: "bad", text: `Résultat inconnu : ${r.error} Le serveur garde peut-être ${before !== null ? "encore la proposition précédente, ou " : ""}une nouvelle proposition que cette page n’a pas reçue. Elle ne peut pas être approuvée d’ici ; votre prochaine demande précisera celle que le serveur garde, s’il en garde une.` })
      } else {
        say({ who: "system", tone: "bad", text: `Échec de la demande : ${r.error}${before !== null ? " Le serveur a retiré la proposition précédente en recevant cette demande ; la prochaine repartira de zéro." : ""}` })
      }
      return false
    }
    const p = r.value
    setCards((c) => ({ ...c, [p.proposal_id]: { proposal: p, state: "pending" } }))
    setCurrent(p.proposal_id)
    say({ who: "assistant", text: p.explanation.trim() || "(le modèle n’a pas donné d’explication)", proposal: p.proposal_id })
    return true
  }, [say, markBusy])

  const decide = useCallback(async (id: number, approve: boolean) => {
    const card = cardsRef.current[id]
    if (!card || card.state !== "pending" || proposingRef.current || decidingRef.current) return
    decidingRef.current = true
    patchCard(id, { state: "sending", note: undefined })
    const r = approve ? await api.approve(id) : await api.refuse(id)
    decidingRef.current = false
    const verb = approve ? "L’approbation" : "Le refus"
    if (!r.ok) {
      if (r.uncertain) {
        if (currentRef.current === id) setCurrent(null)
        setServerMayHold(true)
        patchCard(id, { state: "unknown", note: `${verb} a pu être enregistré ou non : ${r.error} Il n’est pas renvoyé, pour ne pas agir deux fois. Actualisation de l’état…` })
        say({ who: "system", tone: "bad", text: `Proposition « ${card.proposal.workflow?.name ?? "sans nom"} » : résultat inconnu. ${verb} a pu être enregistré ou non.` })
        const fresh = await refresh()
        const wf = card.proposal.workflow
        const active = fresh && wf ? fresh.workflows.some((w) => same(w, wf)) : false
        patchCard(id, {
          note: `${verb} a pu être enregistré ou non : ${r.error} Il n’est pas renvoyé, pour ne pas agir deux fois. ${!fresh
            ? "L’état n’a pas pu être relu non plus ; réessayez « Actualiser » plus tard."
            : active
              ? "État relu : un workflow actif est identique à cette proposition. L’approbation a probablement abouti, à moins qu’une règle identique n’ait déjà été active."
              : "État relu : aucun workflow actif n’est identique à cette proposition."} Si elle est encore en attente sur le serveur, votre prochaine demande la précisera.`,
        })
      } else if (r.status === 409) {
        patchCard(id, { state: "gone", note: `Le serveur ne connaît plus cette proposition : ${r.error}` })
        if (currentRef.current === id) setCurrent(null)
      } else {
        // The handler answered before taking the proposal: it is still pending.
        patchCard(id, { state: "pending", note: `${verb} n’a pas été enregistré : ${r.error}` })
      }
      return
    }
    setApp(r.value)
    if (currentRef.current === id) setCurrent(null)
    const name = card.proposal.workflow?.name ?? "sans nom"
    if (approve && card.proposal.workflow) setApprovedHere({ name, kind: card.proposal.workflow.kind })
    patchCard(id, {
      state: approve ? "approved" : "refused",
      note: approve
        ? `Approuvée. La règle « ${name} » est active pour les événements « ${card.proposal.workflow?.kind ?? "?"} » ; elle remplace celle du même type s’il y en avait une. Elle s’appliquera aux prochains mails lus, ou tout de suite avec « Rejouer ».`
        : "Refusée. Rien n’a changé dans les règles actives.",
    })
    say({ who: "system", tone: approve ? "ok" : "muted", text: approve ? `Proposition approuvée : « ${name} » est active.` : `Proposition « ${name} » refusée.` })
  }, [say, refresh])

  /** After a lost answer the state is read again, since the request may have changed it. */
  const unknownOutcome = useCallback(async (what: string, error: string): Promise<Note> => {
    const fresh = await refresh()
    return { tone: "bad", text: `${what} : résultat inconnu. ${error} ${fresh ? "L’état affiché vient d’être relu." : "L’état n’a pas pu être relu ; réessayez « Actualiser »."}` }
  }, [refresh])

  const readMail = useCallback(async (days: number, limit: number) => {
    setMail((m) => ({ ...m, busy: true, note: { tone: "info", text: `Lecture des mails des ${days} derniers jours (${limit} au plus par compte et par dossier), puis classement par le modèle, un mail à la fois…` } }))
    const before = mailCountRef.current
    const r = await api.readMail(days, limit)
    if (!r.ok) {
      const busy = conflictOf(r)
      if (busy) markBusy(busy)
      const note = busy ? { tone: "bad" as const, text: `Lecture non lancée : ${r.error}` }
        : r.uncertain ? await unknownOutcome("Lecture des mails", r.error) : { tone: "bad" as const, text: `Lecture impossible : ${r.error}` }
      setMail((m) => ({ ...m, busy: false, note }))
      return
    }
    setApp(r.value)
    // The answer holds every mail saved so far, not only this read: a mail read again is updated in place.
    const n = r.value.mails.length
    const added = Math.max(0, n - before)
    const failed = r.value.mails.filter((x) => x.error).length
    const total = `${n} mail${s(n)} enregistré${s(n)} au total`
    setMail({
      busy: false,
      read: true,
      note: !n
        ? { tone: "ok", text: "Lecture terminée : aucun mail trouvé sur cette période." }
        : { tone: failed ? "bad" : "ok", text: `Lecture terminée : ${added ? `${added} nouveau${added > 1 ? "x" : ""}` : "aucun nouveau mail"}, ${total}${failed ? `, dont ${failed} en erreur (voir la colonne Erreur)` : ""}. Les mails relus sont mis à jour à leur place.` },
    })
  }, [unknownOutcome, markBusy])

  const runReplay = useCallback(async (workflowId?: string) => {
    const target = workflowId ?? null
    setReplay({ busy: true, target, note: { tone: "info", text: target === null ? "Rejeu des workflows actifs sur tous les mails enregistrés…" : "Rejeu de ce workflow sur tous les mails enregistrés…" } })
    const r = await api.replay(workflowId)
    if (!r.ok) {
      setReplay({ busy: false, target, note: r.uncertain ? await unknownOutcome("Rejeu", r.error) : { tone: "bad", text: `Rejeu impossible : ${r.error}` } })
      return
    }
    setApp(r.value.app)
    const { runs, errors, workflows } = r.value
    const names = new Map(r.value.app.workflows.map((w) => [String(w.id), String(w.name)]))
    const detail = workflows && workflows.length > 1
      ? ` Détail : ${workflows.map((w) => `« ${names.get(w.id) ?? w.kind} » ${w.runs}${w.errors ? ` (${w.errors} en erreur)` : ""}`).join(", ")}.`
      : ""
    setReplay({
      busy: false,
      target,
      note: errors
        ? { tone: "bad", text: `Rejeu terminé : ${runs} exécution${s(runs)}, dont ${errors} en erreur. La trace ne montre que la dernière.${detail}` }
        : runs
          ? { tone: "ok", text: `Rejeu terminé : ${runs} exécution${s(runs)} sans erreur.${detail}` }
          : { tone: "muted", text: "Rejeu terminé : aucun mail à traiter (déjà traités, sans correspondance, workflow en pause, ou aucun mail lu)." },
    })
  }, [unknownOutcome])

  /**
   * One click on an action route. The screen changes only from the server's answer, never ahead of it; a 404 or 405
   * hides that route's controls, any other failure stays visible on the item.
   */
  const act = useCallback(async (
    route: Route, key: string, set: typeof setTaskOps, call: () => ReturnType<typeof api.taskDone>,
    what: string, check: (fresh: AppState) => Note,
  ) => {
    if (busyItems.current.has(key)) return
    busyItems.current.add(key)
    set((o) => ({ ...o, [key.slice(key.indexOf(":") + 1)]: { busy: true, note: { tone: "info", text: `${what}…` } } }))
    const r = await call()
    let note: Note
    if (r.ok) { setApp(r.value); note = check(r.value) }
    else if (r.unsupported) {
      setMissing((m) => ({ ...m, [route]: true }))
      note = { tone: "muted", text: `Ce serveur ne connaît pas encore cette action (HTTP ${r.status}) : rien n’a changé, le bouton est masqué.` }
    } else if (r.uncertain) note = await unknownOutcome(what, r.error)
    else if (r.status === 404) {
      // The handler's own 404: this item is no longer on the server. The state is read again so the screen matches it.
      const fresh = await refresh()
      note = { tone: "bad", text: `${what} impossible : ${r.error} ${fresh ? "État relu." : "L’état n’a pas pu être relu ; réessayez « Actualiser »."}` }
    } else note = { tone: "bad", text: `${what} impossible : ${r.error}` }
    busyItems.current.delete(key)
    set((o) => ({ ...o, [key.slice(key.indexOf(":") + 1)]: { busy: false, note } }))
  }, [unknownOutcome, refresh])

  const setTask = useCallback((id: string, done: boolean) => act(done ? "done" : "reopen", `task:${id}`, setTaskOps,
    () => (done ? api.taskDone(id) : api.taskReopen(id)), done ? "Clôture de la tâche" : "Réouverture de la tâche", (fresh) => {
      const t = fresh.tasks.find((x) => String(x.id) === id)
      if (!t) return { tone: "bad", text: "Le serveur a répondu, mais cette tâche n’est plus dans son état." }
      if ((t.status === "done") !== done) return { tone: "bad", text: `Le serveur a répondu, mais la tâche est toujours « ${t.status === "done" ? "terminée" : String(t.status)} ».` }
      return { tone: "ok", text: done ? "Marquée terminée." : "Rouverte." }
    }), [act])

  const setWorkflow = useCallback((id: string, enabled: boolean) => act(enabled ? "enable" : "disable", `workflow:${id}`, setWorkflowOps,
    () => (enabled ? api.workflowEnable(id) : api.workflowDisable(id)), enabled ? "Réactivation" : "Mise en pause", (fresh) => {
      const w = fresh.workflows.find((x) => String(x.id) === id)
      if (!w) return { tone: "bad", text: "Le serveur a répondu, mais ce workflow n’est plus dans son état." }
      if (w.enabled === undefined) return { tone: "bad", text: "Le serveur a répondu sans dire si ce workflow est actif : état inconnu." }
      if ((w.enabled !== false) !== enabled) return { tone: "bad", text: `Le serveur a répondu, mais le workflow est toujours ${w.enabled === false ? "en pause" : "actif"}.` }
      return enabled ? { tone: "ok", text: "Réactivé : il s’applique aux prochains mails lus et aux rejeux." } : { tone: "ok", text: "En pause : lectures et rejeux l’ignorent jusqu’à sa réactivation." }
    }), [act])

  const loadTranscript = useCallback(async () => {
    setTranscript((t) => ({ ...t, status: "loading", error: "" }))
    const before = seq.current
    const r = await api.conversation()
    if (r.ok) {
      // The server already holds what this tab said before the read: keep only this tab's own notes from then.
      setMessages((l) => l.filter((m) => m.id > before || m.who === "system"))
      setTranscript({ status: "ready", lines: r.value, error: "" })
    } else if (r.unsupported) {
      setMissing((m) => ({ ...m, conversation: true }))
      setTranscript({ status: "unavailable", lines: [], error: "" })
    } else setTranscript((t) => ({ status: "error", lines: t.lines, error: r.error }))
  }, [])
  // Read only once the server is known to keep a conversation; an older server gets no GET it doesn't know.
  const conversationRoute = missing.conversation ? "no" : routes.conversation
  const loadedOnce = useRef(false)
  useEffect(() => {
    if (conversationRoute === "yes") {
      if (!loadedOnce.current) { loadedOnce.current = true; void loadTranscript() }
    } else if (conversationRoute === "no") setTranscript({ status: "unavailable", lines: [], error: "" })
    else if (conversationRoute === "unknown") setTranscript((t) => ({ ...t, status: "unverified" }))
    else if (!loadedOnce.current) setTranscript((t) => ({ ...t, status: "loading" }))
  }, [conversationRoute, loadTranscript])

  const runAsk = useCallback(async (question: string) => {
    if (askRef.current) return
    askRef.current = true
    setAsk((a) => ({ ...a, busy: true, conflict: null }))
    const r = await api.ask(question)
    askRef.current = false
    if (!r.ok && r.unsupported) setMissing((m) => ({ ...m, ask: true }))
    const busy = !r.ok ? conflictOf(r) : null
    if (!r.ok && busy) {
      // Nothing was asked: the previous answer stays as it was, with the reason next to it.
      markBusy(busy)
      setAsk((a) => ({ ...a, busy: false, conflict: `Question non envoyée : ${r.error}` }))
      return
    }
    setAsk({ busy: false, question, result: r, conflict: null })
  }, [markBusy])

  const runEvent = useCallback(async (kind: string, payload: { [key: string]: Json }) => {
    setEvent({ busy: true, note: { tone: "info", text: `Envoi de l’événement simulé « ${kind} »…` } })
    const r = await api.run(kind, payload)
    if (!r.ok) {
      setEvent({ busy: false, note: r.uncertain ? await unknownOutcome("Événement simulé", r.error) : { tone: "bad", text: `Événement refusé par le serveur : ${r.error}` } })
      return false
    }
    setApp(r.value)
    const errors = r.value.trace.filter((e) => e.status === "error")
    const noWorkflow = errors.some((e) => e.message === "no workflow handles this event kind")
    const done = r.value.trace.filter((e) => e.status === "completed").length
    setEvent({
      busy: false,
      note: noWorkflow
        ? { tone: "bad", text: `Aucun workflow actif ne traite le type « ${kind} » : rien n’a été exécuté.` }
        : errors.length
          ? { tone: "bad", text: `Exécuté avec ${errors.length} erreur${s(errors.length)} : voir la trace ci-dessous.${done ? ` ${done} action${s(done)} simulée${s(done)} avant l’erreur.` : ""}` }
          : { tone: "ok", text: `Exécuté sans erreur : ${done} action${s(done)} simulée${s(done)}. Détail dans la trace ci-dessous.` },
    })
    return true
  }, [unknownOutcome])

  const runDigest = useCallback(async () => {
    if (digestRef.current) return
    digestRef.current = true
    setDigest((d) => ({ ...d, busy: true, conflict: null }))
    const r = await api.digest()
    digestRef.current = false
    const busy = !r.ok ? conflictOf(r) : null
    if (!r.ok && busy) {
      markBusy(busy)
      setDigest((d) => ({ ...d, busy: false, conflict: `Résumé non lancé : ${r.error}` }))
      return
    }
    setDigest({ busy: false, result: { ...r, at: Date.now() }, conflict: null })
  }, [markBusy])

  const value = useMemo<Store>(() => ({
    app, load, loadError, refreshing, refresh, messages, cards, current, serverMayHold, proposing, deciding, propose, decide,
    approvedHere, mail, readMail, replay, runReplay, event, runEvent, digest, runDigest,
    missing, routes, has, recheck, taskOps, setTask, workflowOps, setWorkflow, transcript, loadTranscript, ask, runAsk, serverBusy,
  }), [app, load, loadError, refreshing, refresh, messages, cards, current, serverMayHold, proposing, deciding, propose, decide,
    approvedHere, mail, readMail, replay, runReplay, event, runEvent, digest, runDigest,
    missing, routes, has, recheck, taskOps, setTask, workflowOps, setWorkflow, transcript, loadTranscript, ask, runAsk, serverBusy])
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>
}
