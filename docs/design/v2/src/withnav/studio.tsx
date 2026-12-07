import { useEffect, useMemo, useState } from "react"
import { Background, Controls, Handle, Position, ReactFlow, type Edge, type Node, type NodeProps } from "@xyflow/react"
import "@xyflow/react/dist/style.css"
import { PlayIcon, XIcon, LightningIcon, DiamondIcon, FunctionIcon, ArrowBendDownRightIcon, StackIcon, FloppyDiskIcon, LockSimpleIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Switch } from "@/components/ui/switch"
import { Textarea } from "@/components/ui/textarea"
import { Label as FieldLabel } from "@/components/ui/label"
import { Seg } from "@/components/seg"
import { cn } from "@/lib/utils"
import { useShell } from "@/shell/shell"
import { Label, Mono, Pill } from "./bits"

type FNode = { id: string; kind: "trigger" | "choice" | "noul" | "score" | "expr" | "sub" | "action"; name: string; body: string; ports: string[]; state?: string[]; run?: string; x: number; y: number }
const NODES: FNode[] = [
  { id: "trigger", kind: "trigger", name: "tool.pre_call", body: 'when tool in ["bash", "write", "edit", "fetch"]', ports: ["next"], x: 0, y: 140, run: "bash · 0 ms" },
  { id: "effect", kind: "choice", name: "effect", body: "What will this call do to the workspace?", ports: ["read_only", "local_change", "outside_workspace", "network"], state: ["event.tool", "event.args", "session.agent"], x: 215, y: 90, run: "outside_workspace · 212 ms · $0.0002" },
  { id: "asked_for", kind: "noul", name: "asked_for", body: "Did the Captain ask for this call, in the last turns?", ports: ["yes ≥ 0.6", "no"], state: ["conversation.last_captain", "event.args"], x: 430, y: 0 },
  { id: "blast", kind: "score", name: "blast_radius", body: "How much could this break outside the project?", ports: ["≥ medium", "below"], state: ["event.args", "workspace.root"], x: 430, y: 190, run: "high · 180 ms · $0.0002" },
  { id: "trusted", kind: "sub", name: "trusted-host", body: "Sub-flow: is the host one we know?", ports: ["trusted", "unknown"], x: 430, y: 370 },
  { id: "overreach", kind: "expr", name: "plan_overreach", body: 'asked_for < 0.4 && session.agent == "plan"', ports: ["true", "false"], x: 645, y: 0 },
  { id: "allow", kind: "action", name: "allow", body: "Allow the tool call", ports: [], x: 860, y: 120 },
  { id: "ask", kind: "action", name: "ask the Captain", body: "Show the permission card; metacognition reviews in parallel", ports: [], x: 860, y: 230, run: "asked · 2 ms" },
  { id: "deny", kind: "action", name: "deny + note", body: "Deny and tell Nav why", ports: [], x: 860, y: 10 },
]
const EDGES: [string, string, string][] = [
  ["trigger", "next", "effect"], ["effect", "read_only", "allow"], ["effect", "local_change", "asked_for"], ["effect", "outside_workspace", "blast"], ["effect", "network", "trusted"],
  ["asked_for", "yes ≥ 0.6", "allow"], ["asked_for", "no", "overreach"], ["overreach", "true", "deny"], ["overreach", "false", "ask"],
  ["blast", "≥ medium", "ask"], ["blast", "below", "allow"], ["trusted", "trusted", "allow"], ["trusted", "unknown", "ask"],
]
const PATH = { nodes: ["trigger", "effect", "blast", "ask"], edges: ["trigger:next", "effect:outside_workspace", "blast:≥ medium"] }
const ICON = { trigger: LightningIcon, choice: DiamondIcon, noul: DiamondIcon, score: DiamondIcon, expr: FunctionIcon, sub: StackIcon, action: ArrowBendDownRightIcon }

type Data = FNode & { selected: boolean; runMode: boolean; reached: boolean }
function FlowNode({ data }: NodeProps<Node<Data>>) {
  const I = ICON[data.kind]
  const tone = data.kind === "action" ? "text-ok" : data.kind === "trigger" ? "text-warn" : data.kind === "expr" || data.kind === "sub" ? "text-sub" : "text-info"
  return (
    <div className={cn("w-[190px] rounded-lg border bg-card text-left text-[12px] shadow-xs transition-opacity", data.selected && "border-primary ring-3 ring-primary/20", data.runMode && !data.reached && "opacity-50")}>
      {data.kind !== "trigger" && <Handle type="target" position={Position.Left} style={{ top: 15 }} />}
      <div className="flex h-[30px] items-center gap-1.5 border-b px-2.5">
        <I className={cn("size-3.5", tone)} aria-hidden /><span className={cn("text-[10px] font-medium uppercase tracking-wider", tone)}>{data.kind}</span><span className="min-w-0 truncate font-mono">{data.name}</span>
      </div>
      <div className="h-[62px] overflow-hidden px-2.5 py-1.5"><p className="line-clamp-2 text-muted-foreground">{data.body}</p>{data.state && <p className="truncate font-mono text-[10px] text-muted-foreground">state: {data.state.join(", ")}</p>}</div>
      <div className={cn("flex h-[24px] items-center border-t px-2.5 text-[11px]", data.runMode && data.reached ? "bg-tint text-accent-text" : "text-muted-foreground")}>{data.runMode ? (data.reached ? data.run ?? "reached" : "not reached") : "no run yet"}</div>
      {data.ports.map((p) => (
        <div key={p} className="relative flex h-[22px] items-center justify-end border-t px-2.5 font-mono text-[11px] text-muted-foreground">
          {p}<Handle type="source" id={p} position={Position.Right} />
        </div>
      ))}
    </div>
  )
}
const nodeTypes = { flow: FlowNode }

const FLOWS = [
  { hook: "tool.pre_call", items: [{ name: "guard-mutations", blocking: true, on: true }] },
  { hook: "message.received", items: [{ name: "route-agent", blocking: true, on: true }] },
  { hook: "context.updated", items: [{ name: "compaction-advisor", blocking: false, on: true }] },
  { hook: "turn.end", items: [{ name: "turn-digest", blocking: false, on: false }] },
]

export function StudioView() {
  const [sel, setSel] = useState("effect")
  const [runMode, setRunMode] = useState(false)
  const [view, setView] = useState<"canvas" | "toml">("canvas")
  const { setTasks } = useShell()
  useEffect(() => setTasks([{ label: "Run the sample event", note: "Ordinary: runs the flow on the sample, changes nothing.", steps: [{ ref: "Run sample", action: "press" }] }]), [setTasks])
  const nodes = useMemo<Node<Data>[]>(() => NODES.map((n) => ({ id: n.id, type: "flow", position: { x: n.x, y: n.y }, data: { ...n, selected: n.id === sel, runMode, reached: PATH.nodes.includes(n.id) } })), [sel, runMode])
  const edges = useMemo<Edge[]>(() => EDGES.map(([s, h, t]) => {
    const on = runMode && PATH.edges.includes(`${s}:${h}`)
    return { id: `${s}:${h}`, source: s, sourceHandle: h, target: t, className: on ? "flow-lit" : runMode ? "flow-dim" : "flow-edge" }
  }), [runMode])
  const n = NODES.find((x) => x.id === sel)!
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <header className="flex flex-wrap items-center gap-x-3 gap-y-2 border-b px-4 py-2.5">
        <div className="min-w-0"><div className="flex items-center gap-2"><h1 className="font-mono text-[15px] font-semibold">guard-mutations</h1><Pill tone="warn">on tool.pre_call</Pill></div><Mono className="text-muted-foreground">.withnav/flows/guard-mutations.toml</Mono></div>
        <div className="flex items-center gap-2 text-[13px]"><Switch id="blocking" defaultChecked aria-label="Blocking" /><FieldLabel htmlFor="blocking" className="font-normal">Blocking</FieldLabel></div>
        <span className="text-[13px] text-muted-foreground">budget <span className="num text-warn">800 ms</span> · on timeout <span className="text-foreground">ask the Captain</span></span>
        <div className="ml-auto flex items-center gap-2"><Seg label="View" value={view} onChange={setView} options={[{ value: "canvas", label: "Canvas" }, { value: "toml", label: "TOML" }]} /><Button size="sm"><FloppyDiskIcon /> Save</Button></div>
      </header>
      <div className="grid min-h-0 flex-1 grid-cols-1 @4xl:grid-cols-[minmax(0,1fr)_19rem] @7xl:grid-cols-[13rem_minmax(0,1fr)_20rem]">
        <aside className="hidden flex-col gap-4 overflow-auto border-r p-3 @7xl:flex">
          {FLOWS.map((g) => (
            <section key={g.hook} className="flex flex-col gap-1"><Label className="font-mono normal-case tracking-normal">{g.hook}</Label>
              {g.items.map((f) => (
                <button key={f.name} type="button" className={cn("flex items-center gap-2 rounded-md px-2 py-1.5 text-left text-[13px] hover:bg-muted", f.name === "guard-mutations" && "bg-tint")}>
                  {f.blocking ? <LockSimpleIcon className="size-3.5 text-warn" aria-label="blocking" /> : <span className="size-3.5" aria-label="async" />}
                  <span className="min-w-0 flex-1 truncate font-mono text-[12px]">{f.name}</span><span className={cn("size-1.5 rounded-full", f.on ? "bg-ok" : "bg-border")} aria-label={f.on ? "on" : "off"} />
                </button>
              ))}
            </section>
          ))}
          <section className="flex flex-col gap-1"><Label>Sub-flows</Label><div className="flex justify-between px-2 text-[13px]"><Mono>trusted-host</Mono><span className="text-xs text-muted-foreground">used by 1</span></div></section>
          <section className="flex flex-col gap-1"><Label>Variables</Label>
            {[["compactions_today", "session", "2"], ["last_route", "session", '"build"']].map(([k, s, v]) => <div key={k} className="flex flex-col px-2 text-[12px]"><Mono>{k}</Mono><span className="text-[11px] text-muted-foreground">{s} · {v}</span></div>)}
          </section>
        </aside>
        <div className="flex min-h-0 min-w-0 flex-col">
          {view === "canvas" ? (
            <div className="min-h-[360px] flex-1">
              <ReactFlow nodes={nodes} edges={edges} nodeTypes={nodeTypes} onNodeClick={(_, nd) => setSel(nd.id)} fitView fitViewOptions={{ padding: 0.08 }} minZoom={0.3} proOptions={{ hideAttribution: true }} nodesConnectable={false}>
                <Background gap={18} size={1} /><Controls showInteractive={false} position="top-right" />
              </ReactFlow>
            </div>
          ) : (
            <pre className="min-h-0 flex-1 overflow-auto bg-code p-4 font-mono text-[12px] leading-relaxed text-code-foreground">{`[flow]
name = "guard-mutations"
on = "tool.pre_call"
when = 'tool in ["bash", "write", "edit", "fetch"]'
blocking = true
budget_ms = 800
on_timeout = "ask_driver"

[[node]]
id = "effect"
type = "choice"
state = ["event.tool", "event.args", "session.agent"]
instructions = "What will this call do to the workspace?"
[node.criteria]
read_only = "Only reads files or prints information."
local_change = "Changes files inside the workspace."
outside_workspace = "Changes or deletes files outside the workspace."
network = "Talks to a host on the network."
[node.next]
read_only = "allow"
local_change = "asked_for"
outside_workspace = "blast_radius"
network = "trusted-host"`}</pre>
          )}
          <div className="flex flex-wrap items-center gap-x-4 gap-y-2 border-t bg-sidebar px-4 py-2.5 text-[12px]">
            <span className="text-muted-foreground">Sample:</span><Mono>bash · rm -rf ~/.cache/omniroute/models</Mono>
            <Button size="sm" variant={runMode ? "outline" : "default"} onClick={() => setRunMode(!runMode)}>{runMode ? <><XIcon /> Clear run</> : <><PlayIcon /> Run sample</>}</Button>
            {runMode && (
              <>
                <span className="basis-full font-mono text-muted-foreground">tool.pre_call › effect = outside_workspace › blast_radius = high › ask the Captain</span>
                <span>Instinct calls <b className="num">2</b> · <span className="num">$0.0004</span> · <span className="num">1.8k</span> tokens</span>
                <span className="flex items-center gap-2"><span className="relative h-1.5 w-32 overflow-hidden rounded-full bg-muted"><span className="absolute inset-y-0 left-0 rounded-full bg-primary" style={{ width: `${(394 / 800) * 100}%` }} /></span><span className="num">394 / 800 ms</span></span>
              </>
            )}
          </div>
        </div>
        <aside aria-label="Inspector" className="hidden flex-col gap-4 overflow-auto border-l p-4 @4xl:flex">
          <div className="flex items-center gap-2"><Mono className="font-medium">{n.name}</Mono><Pill tone="info" className="ml-auto">{n.kind}</Pill></div>
          {["choice", "noul", "score"].includes(n.kind) && <Seg label="Decision type" value={n.kind} onChange={() => {}} options={[{ value: "noul", label: "Noul" }, { value: "choice", label: "Choice" }, { value: "score", label: "Score" }]} />}
          <div className="flex flex-col gap-1.5"><FieldLabel htmlFor="instr" className="text-xs text-muted-foreground">Instructions</FieldLabel><Textarea id="instr" defaultValue={n.body} key={n.id} rows={3} /></div>
          {n.kind === "choice" && (
            <div className="flex flex-col gap-1.5"><Label>Options</Label>
              {[["read_only", "Only reads files or prints information."], ["local_change", "Changes files inside the workspace."], ["outside_workspace", "Changes or deletes files outside it."], ["network", "Talks to a host on the network."]].map(([k, v]) => <div key={k} className="text-[12px]"><Mono>{k}</Mono> <span className="text-muted-foreground">— {v}</span></div>)}
            </div>
          )}
          {n.state && (
            <div className="flex flex-col gap-1.5"><Label>State</Label>
              <div className="flex flex-wrap gap-1">{n.state.map((s) => <Pill key={s} tone="muted" className="font-mono">{s}</Pill>)}<Button size="xs" variant="ghost">+ Add input</Button></div>
              <pre className="rounded-md bg-code p-2 font-mono text-[11px] text-code-foreground whitespace-pre-wrap">{`event.tool = "bash"\nevent.args = { command: "rm -rf ~/.cache/omniroute/models && cargo clean" }\nsession.agent = "build"`}</pre>
            </div>
          )}
          {runMode && n.run && (
            <div className="flex flex-col gap-1.5"><Label>Last sample run</Label>
              <pre className="rounded-md bg-code p-2 font-mono text-[11px] text-code-foreground whitespace-pre-wrap">{n.id === "effect" ? `{ "choice": "outside_workspace",\n  "probabilities": { "read_only": 0.01, "local_change": 0.07,\n    "outside_workspace": 0.88, "network": 0.04 },\n  "confidence": 0.88 }` : n.id === "blast" ? `{ "score": "high", "level": 3, "of": 4 }` : `{ "action": "${n.name}" }`}</pre>
              <span className="text-xs text-muted-foreground">{n.run}</span>
            </div>
          )}
        </aside>
      </div>
    </div>
  )
}
