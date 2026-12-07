import { createContext, useContext, useEffect, useMemo, useReducer, useRef, useState, type ReactNode } from "react"
import { toast } from "@/components/ui/toast"
import { useShell } from "@/shell/shell"
import { makeWorst, type Dataset } from "@/lib/utils"
import { INIT, WORST, items, needs, reduce, runs, sources, steps, telegram, timeline, workflows, type Cmd, type State, type Topic } from "./model"

const worst = makeWorst(WORST)

// Everything a screen shows comes from here, already shaped for the chosen dataset.
export function view(s: State, data: Dataset) {
  const v = {
    items: items(s), needs: needs(s), sources: sources(s), timeline: timeline(s), workflows: workflows(s),
    telegram: telegram(s),
    steps: (id: string) => steps(s, id), runs: (id: string) => runs(s, id),
  }
  if (data === "worst") {
    return {
      ...v, items: worst(v.items), needs: worst(v.needs), sources: worst(v.sources), timeline: worst(v.timeline), workflows: worst(v.workflows),
      telegram: worst(v.telegram), steps: (id: string) => worst(steps(s, id)), runs: (id: string) => worst(runs(s, id)),
    }
  }
  if (data === "empty") {
    const tg = { general: [{ who: "coord" as const, t: "Tue 07:30", text: "Hello. I’m the Coordinator. Connect a mailbox or forward me a bill, and I’ll take it from there." }], budget: [], tech: [], shopping: [] }
    return { ...v, items: {}, needs: [], sources: [], timeline: [], workflows: [], telegram: tg as Record<Topic, typeof v.telegram.general>, steps: () => [], runs: () => [] }
  }
  return v
}
export type View = ReturnType<typeof view>

type Nav = { item: string; wf: string; studioTab: "workflow" | "flow" | "runs"; workTab: "open" | "done" | "all"; topic: Topic; tg: boolean }
type Store = {
  s: State; v: View; run: (c: Cmd) => void
  nav: Nav; setNav: (p: Partial<Nav>) => void
  openItem: (id: string) => void; openWorkflow: (id: string, tab?: Nav["studioTab"]) => void
}
const Ctx = createContext<Store | null>(null)
export const useStore = () => useContext(Ctx)!

export function AssistantStore({ children }: { children: ReactNode }) {
  const shell = useShell()
  const [s, run] = useReducer(reduce, INIT)
  const [nav, setNavState] = useState<Nav>({ item: "inv-nov", wf: "childcare", studioTab: "workflow", workTab: "open", topic: "budget", tg: true })
  const v = useMemo(() => view(s, shell.data), [s, shell.data])
  const lastNote = useRef<number | null>(null)
  useEffect(() => {
    if (s.note && s.note.id !== lastNote.current) { lastNote.current = s.note.id; toast(s.note.text) }
  }, [s.note])
  const store = useMemo<Store>(() => ({
    s, v, run, nav,
    setNav: (p) => setNavState((n) => ({ ...n, ...p })),
    openItem: (id) => { setNavState((n) => ({ ...n, item: id })); shell.setScreen("detail") },
    openWorkflow: (id, tab = "workflow") => { setNavState((n) => ({ ...n, wf: id, studioTab: tab })); shell.setScreen("studio") },
  }), [s, v, nav, shell])
  return <Ctx.Provider value={store}>{children}</Ctx.Provider>
}
