import { useEffect, useMemo, useRef, useState } from "react"
import { Background, Controls, ReactFlow, type Edge, type Node } from "@xyflow/react"
import "@xyflow/react/dist/style.css"
import { PlayIcon, StopIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Seg } from "@/components/seg"
import { cn } from "@/lib/utils"

// classify-mail: a decision flow. One choice, no waiting, no side effects. A workflow calls it; it never schedules anything.
const N = (id: string, x: number, y: number, label: string, kind: "in" | "q" | "out", sub?: string): Node => ({
  id, position: { x, y }, data: { label: <div><div className="font-medium">{label}</div>{sub && <div className="text-[11px] text-muted-foreground">{sub}</div>}</div> },
  type: kind === "in" ? "input" : kind === "out" ? "output" : "default", className: `flow-${kind}`, draggable: false, connectable: false,
})
const NODES: Node[] = [
  N("in", 170, 0, "Mail from the Régie", "in", "sender checked by the workflow"),
  N("pdf", 170, 100, "Has a PDF attached?", "q"),
  N("kw", 70, 210, "Words in subject and PDF", "q", "facture · reçu · relance"),
  N("invoice", -120, 330, "invoice", "out", "→ create a bill item"),
  N("receipt", 60, 330, "receipt", "out", "→ call match-receipt"),
  N("reminder", 240, 330, "reminder", "out", "→ ask once in Budget"),
  N("other", 430, 330, "other", "out", "→ a digest line, no task"),
]
const E = (id: string, s: string, t: string, label?: string): Edge => ({ id, source: s, target: t, label, type: "smoothstep", className: "flow-edge" })
const EDGES: Edge[] = [
  E("e1", "in", "pdf"), E("e2", "pdf", "kw", "yes"), E("e3", "pdf", "other", "no"),
  E("e4", "kw", "invoice", "facture"), E("e5", "kw", "receipt", "reçu"), E("e6", "kw", "reminder", "relance"), E("e7", "kw", "other", "none"),
]
const PATHS = {
  "#41": { label: "Run #41 · invoice", nodes: ["in", "pdf", "kw", "invoice"], edges: ["e1", "e2", "e4"] },
  "#42": { label: "Run #42 · receipt", nodes: ["in", "pdf", "kw", "receipt"], edges: ["e1", "e2", "e5"] },
}

export function DecisionFlow({ hasReceipt }: { hasReceipt: boolean }) {
  const [runId, setRunId] = useState<keyof typeof PATHS>(hasReceipt ? "#42" : "#41")
  const [stepN, setStepN] = useState(-1)
  const [playing, setPlaying] = useState(false)
  const timer = useRef<number | null>(null)
  const path = PATHS[runId]
  const stop = () => { if (timer.current) window.clearInterval(timer.current); timer.current = null; setPlaying(false) }
  const replay = () => {
    stop(); setStepN(0); setPlaying(true)
    timer.current = window.setInterval(() => setStepN((n) => { if (n >= path.nodes.length - 1) { stop(); return n } return n + 1 }), 450)
  }
  useEffect(() => stop, [])
  useEffect(() => { stop(); setStepN(-1) }, [runId])
  const lit = stepN < 0 ? path.nodes : path.nodes.slice(0, stepN + 1)
  const nodes = useMemo(() => NODES.map((n) => ({ ...n, className: cn(n.className, lit.includes(n.id) && "flow-lit") })), [lit])
  const edges = useMemo(() => EDGES.map((e) => { const k = path.edges.indexOf(e.id); return { ...e, className: cn("flow-edge", k > -1 && k < lit.length - 1 && "flow-lit") } }), [lit, path])
  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        <Seg label="Run to replay" value={runId} onChange={setRunId} options={(Object.keys(PATHS) as (keyof typeof PATHS)[]).filter((k) => k === "#41" || hasReceipt).map((k) => ({ value: k, label: PATHS[k].label }))} />
        {playing ? (
          <Button size="sm" variant="outline" onClick={() => { stop(); setStepN(-1) }}><StopIcon /> Stop</Button>
        ) : (
          <Button size="sm" variant="outline" onClick={replay} aria-label={`Replay ${PATHS[runId].label}`}><PlayIcon /> Replay</Button>
        )}
        <span className="text-xs text-muted-foreground">Read-only here. Edit by asking the Coordinator.</span>
      </div>
      <div className="h-[420px] overflow-hidden rounded-xl border bg-card" aria-label="classify-mail decision flow">
        <ReactFlow nodes={nodes} edges={edges} fitView fitViewOptions={{ padding: 0.15 }} nodesDraggable={false} nodesConnectable={false} elementsSelectable={false} proOptions={{ hideAttribution: true }} panOnScroll={false} zoomOnScroll={false}>
          <Background gap={16} size={1} />
          <Controls showInteractive={false} position="top-right" />
        </ReactFlow>
      </div>
    </div>
  )
}
