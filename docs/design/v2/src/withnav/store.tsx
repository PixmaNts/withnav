import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { toast } from "@/components/ui/toast"
import { useShell } from "@/shell/shell"
import { makeWorst } from "@/lib/utils"
import { MEMORY, WORKSPACES, WORST, type MemItem, type Workspace } from "./data"

const worst = makeWorst(WORST)

export type Review = "reviewing" | "wait" | "held" | "unavailable" | "cancelled" | "allowed"
export type PermAnswer = "once" | "always" | "reject" | null
export type Perm = { review: Review; answer: PermAnswer; message?: string }
export type Verdict = "useful" | "noise" | "dismissed" | null

type State = {
  ws: string; session: string; agent: "build" | "plan"
  override: { build?: { model: string; variant: string }; plan?: { model: string; variant: string } }
  perms: Record<string, Perm>
  verdict: Verdict; question: number | null; remembered: boolean; proposed: "open" | "accepted" | "rejected"
  muted: Record<string, boolean>
  mem: MemItem[]; memNeeds: Record<string, "accepted" | "rejected" | undefined>
  paletteOpen: boolean; pickerOpen: boolean; panel: "session" | "intent" | "crew" | "ext" | "config"
  sidebarOpen: boolean; detailsOpen: boolean
}
const INIT: State = {
  ws: "ra", session: "refactor-parser", agent: "build", override: {},
  perms: {
    rm: { review: "reviewing", answer: null },
    edit: { review: "allowed", answer: "once" },
    gh: { review: "wait", answer: null },
  },
  verdict: null, question: null, remembered: true, proposed: "open", muted: { "nvim-lsp-setup": true },
  mem: MEMORY, memNeeds: {}, paletteOpen: false, pickerOpen: false, panel: "session", sidebarOpen: false, detailsOpen: false,
}

type Store = State & {
  set: (p: Partial<State> | ((s: State) => Partial<State>)) => void
  answer: (id: string, a: Exclude<PermAnswer, null>, message?: string) => void
  hold: (id: string) => void
  workspaces: Workspace[]
  w: <T,>(v: T) => T
  waiting: { ws: Workspace; s: Workspace["sessions"][number]; perm: string }[]
}
const Ctx = createContext<Store | null>(null)
export const useNav = () => useContext(Ctx)!

export function NavStore({ children }: { children: ReactNode }) {
  const { data, screen } = useShell()
  const [s, setS] = useState<State>(INIT)
  const set = useCallback((p: Partial<State> | ((s: State) => Partial<State>)) => setS((x) => ({ ...x, ...(typeof p === "function" ? p(x) : p) })), [])
  const w = useCallback(<T,>(v: T) => (data === "worst" ? worst(v) : v), [data])

  // The review of the rm call concludes "wait" a few seconds after you first look at it, unless you answered first.
  const timer = useRef<number | null>(null)
  useEffect(() => {
    if (screen !== "session" || s.perms.rm.review !== "reviewing" || timer.current) return
    timer.current = window.setTimeout(() => setS((x) => x.perms.rm.review === "reviewing" && !x.perms.rm.answer ? { ...x, perms: { ...x.perms, rm: { ...x.perms.rm, review: "wait" } } } : x), 3500)
  }, [screen, s.perms.rm.review])

  const answer = useCallback((id: string, a: Exclude<PermAnswer, null>, message?: string) => {
    setS((x) => {
      const p = x.perms[id]
      const review: Review = p.review === "reviewing" ? "cancelled" : p.review
      return { ...x, perms: { ...x.perms, [id]: { review, answer: a, message } } }
    })
    toast(a === "reject" ? "Denied. Nav proposes an alternative." : a === "always" ? "Allowed for this folder." : "Allowed once.")
  }, [])
  const hold = useCallback((id: string) => setS((x) => ({ ...x, perms: { ...x.perms, [id]: { ...x.perms[id], review: "held" } } })), [])

  const workspaces = useMemo(() => (data === "empty" ? [] : w(WORKSPACES)).map((ws) => ({
    ...ws, sessions: ws.sessions.map((ss) => {
      const id = ss.id === "refactor-parser" ? "rm" : ss.id === "combo-routing" ? "gh" : null
      const still = id ? !s.perms[id].answer : false
      return { ...ss, state: ss.state === "waiting" && !still ? ("idle" as const) : ss.state, muted: s.muted[ss.id] ?? ss.muted }
    }),
  })), [data, w, s.perms, s.muted])
  const waiting = useMemo(() => workspaces.flatMap((ws) => ws.sessions.filter((x) => x.state === "waiting").map((x) => ({ ws, s: x, perm: x.id === "refactor-parser" ? "rm" : "gh" }))), [workspaces])

  const store = useMemo<Store>(() => ({ ...s, set, answer, hold, workspaces, w, waiting }), [s, set, answer, hold, workspaces, w, waiting])
  return <Ctx.Provider value={store}>{children}</Ctx.Provider>
}
