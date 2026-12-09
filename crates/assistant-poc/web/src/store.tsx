import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { api, type AppState, type Digest, type DigestFailure, type Json, type Proposal, type Workflow } from "./api"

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

/** The latest digest asked from this tab; kept here so it survives a change of screen, never saved. */
export type DigestView = { busy: boolean; result: { ok: true; value: Digest; at: number } | (DigestFailure & { at: number }) | null }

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
  replay: Activity
  runReplay: () => Promise<void>
  event: Activity
  runEvent: (kind: string, payload: { [key: string]: Json }) => Promise<boolean>
  digest: DigestView
  runDigest: () => Promise<void>
}

const Ctx = createContext<Store | null>(null)
export const useStore = () => useContext(Ctx)!

const s = (n: number) => (n > 1 ? "s" : "")
const same = (a: Workflow, b: Workflow) => JSON.stringify(a) === JSON.stringify(b)

export function StoreProvider({ children }: { children: ReactNode }) {
  const [app, setApp] = useState<AppState | null>(null)
  const [load, setLoad] = useState<Store["load"]>("loading")
  const [loadError, setLoadError] = useState("")
  const [refreshing, setRefreshing] = useState(false)
  const [messages, setMessages] = useState<Msg[]>([])
  const [cards, setCards] = useState<Record<number, Card>>({})
  const [current, setCurrent] = useState<number | null>(null)
  const [serverMayHold, setServerMayHold] = useState(false)
  const [proposing, setProposing] = useState(false)
  const [approvedHere, setApprovedHere] = useState<Store["approvedHere"]>(null)
  const [mail, setMail] = useState<Store["mail"]>({ busy: false, note: null, read: false })
  const [replay, setReplay] = useState<Activity>({ busy: false, note: null })
  const [event, setEvent] = useState<Activity>({ busy: false, note: null })
  const [digest, setDigest] = useState<DigestView>({ busy: false, result: null })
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

  const say = useCallback((m: Omit<Msg, "id">) => setMessages((l) => [...l, { ...m, id: ++seq.current }]), [])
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
  useEffect(() => { void refresh() }, [refresh])

  const propose = useCallback(async (message: string) => {
    if (proposingRef.current || decidingRef.current) return false
    proposingRef.current = true
    const before = currentRef.current
    setCurrent(null)
    say({ who: "owner", text: message })
    setProposing(true)
    const r = await api.propose(message)
    proposingRef.current = false
    setProposing(false)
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
        say({ who: "system", tone: "bad", text: `Résultat inconnu : ${r.error} Le serveur garde peut-être ${before !== null ? `encore la proposition #${before}, ou ` : ""}une nouvelle proposition que cette page n’a pas reçue. Elle ne peut pas être approuvée d’ici ; votre prochaine demande précisera celle que le serveur garde, s’il en garde une.` })
      } else {
        say({ who: "system", tone: "bad", text: `Échec de la demande : ${r.error}${before !== null ? ` Le serveur a retiré la proposition #${before} en recevant cette demande ; la prochaine repartira de zéro.` : ""}` })
      }
      return false
    }
    const p = r.value
    setCards((c) => ({ ...c, [p.proposal_id]: { proposal: p, state: "pending" } }))
    setCurrent(p.proposal_id)
    say({ who: "assistant", text: p.explanation.trim() || "(le modèle n’a pas donné d’explication)", proposal: p.proposal_id })
    return true
  }, [say])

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
        say({ who: "system", tone: "bad", text: `Proposition #${id} : résultat inconnu. ${verb} a pu être enregistré ou non.` })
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
    say({ who: "system", tone: approve ? "ok" : "muted", text: approve ? `Proposition #${id} approuvée : « ${name} » est active.` : `Proposition #${id} refusée.` })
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
      const note = r.uncertain ? await unknownOutcome("Lecture des mails", r.error) : { tone: "bad" as const, text: `Lecture impossible : ${r.error}` }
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
  }, [unknownOutcome])

  const runReplay = useCallback(async () => {
    setReplay({ busy: true, note: { tone: "info", text: "Rejeu du dernier workflow approuvé sur tous les mails enregistrés…" } })
    const r = await api.replay()
    if (!r.ok) {
      setReplay({ busy: false, note: r.uncertain ? await unknownOutcome("Rejeu", r.error) : { tone: "bad", text: `Rejeu impossible : ${r.error}` } })
      return
    }
    setApp(r.value.app)
    const { runs, errors } = r.value
    setReplay({
      busy: false,
      note: errors
        ? { tone: "bad", text: `Rejeu terminé : ${runs} exécution${s(runs)}, dont ${errors} en erreur. La trace ne montre que la dernière.` }
        : runs
          ? { tone: "ok", text: `Rejeu terminé : ${runs} exécution${s(runs)} sans erreur.` }
          : { tone: "muted", text: "Rejeu terminé : aucun mail à traiter (déjà traités par cette règle, sans correspondance, ou aucun mail lu)." },
    })
  }, [unknownOutcome])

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
    setDigest((d) => ({ ...d, busy: true }))
    const r = await api.digest()
    digestRef.current = false
    setDigest({ busy: false, result: { ...r, at: Date.now() } })
  }, [])

  const value = useMemo<Store>(() => ({
    app, load, loadError, refreshing, refresh, messages, cards, current, serverMayHold, proposing, deciding, propose, decide,
    approvedHere, mail, readMail, replay, runReplay, event, runEvent, digest, runDigest,
  }), [app, load, loadError, refreshing, refresh, messages, cards, current, serverMayHold, proposing, deciding, propose, decide,
    approvedHere, mail, readMail, replay, runReplay, event, runEvent, digest, runDigest])
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>
}
