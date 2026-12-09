import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { api, type AppState, type Proposal } from "./api"

export type Tone = "ok" | "bad" | "info" | "muted"
export type Note = { text: string; tone: Tone }

/** Kept by this tab only: the server stores no conversation, so a reload starts it again. */
export type Msg = { id: number; who: "owner" | "assistant" | "system"; text: string; tone?: Tone; proposal?: number }

/**
 * The card for one proposal. "replaced": the owner sent another request, which takes the server's pending slot
 * even when it fails. "gone": the server answered 409, so it can no longer be approved or refused.
 */
export type Card = {
  proposal: Proposal
  state: "pending" | "sending" | "approved" | "refused" | "replaced" | "gone"
  note?: string
}

type Store = {
  app: AppState | null
  load: "loading" | "ready" | "error"
  loadError: string
  refreshing: boolean
  refresh: () => Promise<void>
  messages: Msg[]
  cards: Record<number, Card>
  current: number | null
  proposing: boolean
  propose: (message: string) => Promise<boolean>
  decide: (id: number, approve: boolean) => Promise<void>
  approvedHere: { name: string; kind: string } | null
  mail: { busy: boolean; note: Note | null; read: boolean }
  readMail: (days: number, limit: number) => Promise<void>
  replay: { busy: boolean; note: Note | null }
  runReplay: () => Promise<void>
}

const Ctx = createContext<Store | null>(null)
export const useStore = () => useContext(Ctx)!

export function StoreProvider({ children }: { children: ReactNode }) {
  const [app, setApp] = useState<AppState | null>(null)
  const [load, setLoad] = useState<Store["load"]>("loading")
  const [loadError, setLoadError] = useState("")
  const [refreshing, setRefreshing] = useState(false)
  const [messages, setMessages] = useState<Msg[]>([])
  const [cards, setCards] = useState<Record<number, Card>>({})
  const [current, setCurrent] = useState<number | null>(null)
  const [proposing, setProposing] = useState(false)
  const [approvedHere, setApprovedHere] = useState<Store["approvedHere"]>(null)
  const [mail, setMail] = useState<Store["mail"]>({ busy: false, note: null, read: false })
  const [replay, setReplay] = useState<Store["replay"]>({ busy: false, note: null })
  const seq = useRef(0)
  const currentRef = useRef<number | null>(null)
  currentRef.current = current

  const say = useCallback((m: Omit<Msg, "id">) => setMessages((l) => [...l, { ...m, id: ++seq.current }]), [])
  const patchCard = (id: number, p: Partial<Card>) => setCards((c) => (c[id] ? { ...c, [id]: { ...c[id], ...p } } : c))

  const refresh = useCallback(async () => {
    setRefreshing(true)
    const r = await api.state()
    setRefreshing(false)
    if (r.ok) { setApp(r.value); setLoad("ready"); setLoadError("") }
    else { setLoadError(r.error); setLoad((l) => (l === "ready" ? "ready" : "error")) }
  }, [])
  useEffect(() => { void refresh() }, [refresh])

  const propose = useCallback(async (message: string) => {
    // The server takes its pending proposal as soon as a request arrives, whatever the outcome.
    const before = currentRef.current
    if (before !== null) setCards((c) => (c[before]?.state === "pending" ? { ...c, [before]: { ...c[before], state: "replaced" } } : c))
    setCurrent(null)
    say({ who: "owner", text: message })
    setProposing(true)
    const r = await api.propose(message)
    setProposing(false)
    if (!r.ok) {
      say({ who: "system", tone: "bad", text: `Échec de la demande : ${r.error}${before !== null ? " La proposition précédente n'est plus en attente ; la prochaine demande repartira de zéro." : ""}` })
      return false
    }
    const p = r.value
    setCards((c) => ({ ...c, [p.proposal_id]: { proposal: p, state: "pending" } }))
    setCurrent(p.proposal_id)
    say({ who: "assistant", text: p.explanation.trim() || "(le modèle n'a pas donné d'explication)", proposal: p.proposal_id })
    return true
  }, [say])

  const decide = useCallback(async (id: number, approve: boolean) => {
    const card = cards[id]
    if (!card || card.state !== "pending") return
    patchCard(id, { state: "sending" })
    const r = approve ? await api.approve(id) : await api.refuse(id)
    if (!r.ok) {
      if (r.status === 409) {
        patchCard(id, { state: "gone", note: `Le serveur ne connaît plus cette proposition : ${r.error}` })
        if (currentRef.current === id) setCurrent(null)
      } else {
        patchCard(id, { state: "pending", note: `${approve ? "Approbation" : "Refus"} non enregistré : ${r.error}` })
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
        ? `Approuvée. La règle « ${name} » est active pour les événements « ${card.proposal.workflow?.kind ?? "?"} » ; elle remplace celle du même type s'il y en avait une. Elle s'appliquera aux prochains mails lus, ou tout de suite avec « Rejouer ».`
        : "Refusée. Rien n'a changé dans les règles actives.",
    })
    say({ who: "system", tone: approve ? "ok" : "muted", text: approve ? `Proposition #${id} approuvée : « ${name} » est active.` : `Proposition #${id} refusée.` })
  }, [cards, say])

  const readMail = useCallback(async (days: number, limit: number) => {
    setMail((m) => ({ ...m, busy: true, note: { tone: "info", text: `Lecture des mails des ${days} derniers jours (${limit} au plus), puis classement par le modèle, un mail à la fois…` } }))
    const r = await api.readMail(days, limit)
    if (!r.ok) { setMail((m) => ({ ...m, busy: false, note: { tone: "bad", text: `Lecture impossible : ${r.error}` } })); return }
    setApp(r.value)
    const n = r.value.mails.length
    const failed = r.value.mails.filter((x) => x.error).length
    setMail({
      busy: false,
      read: true,
      note: !n
        ? { tone: "ok", text: "Aucun mail trouvé sur cette période." }
        : failed
          ? { tone: "bad", text: `${n} mail${n > 1 ? "s" : ""} lu${n > 1 ? "s" : ""}, dont ${failed} en erreur (voir la colonne Erreur).` }
          : { tone: "ok", text: `${n} mail${n > 1 ? "s" : ""} lu${n > 1 ? "s" : ""} et classé${n > 1 ? "s" : ""}.` },
    })
  }, [])

  const runReplay = useCallback(async () => {
    setReplay({ busy: true, note: { tone: "info", text: "Rejeu du dernier workflow approuvé sur les mails du dernier lot…" } })
    const r = await api.replay()
    if (!r.ok) { setReplay({ busy: false, note: { tone: "bad", text: `Rejeu impossible : ${r.error}` } }); return }
    setApp(r.value.app)
    const { runs, errors } = r.value
    setReplay({
      busy: false,
      note: errors
        ? { tone: "bad", text: `Rejeu terminé : ${runs} exécution${runs > 1 ? "s" : ""}, dont ${errors} en erreur. La trace ne montre que la dernière.` }
        : runs
          ? { tone: "ok", text: `Rejeu terminé : ${runs} exécution${runs > 1 ? "s" : ""} sans erreur.` }
          : { tone: "muted", text: "Rejeu terminé : aucun mail à traiter (déjà traités par cette règle, sans correspondance, ou aucun mail lu)." },
    })
  }, [])

  const value = useMemo<Store>(() => ({
    app, load, loadError, refreshing, refresh, messages, cards, current, proposing, propose, decide, approvedHere,
    mail, readMail, replay, runReplay,
  }), [app, load, loadError, refreshing, refresh, messages, cards, current, proposing, propose, decide, approvedHere, mail, readMail, replay, runReplay])
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>
}
