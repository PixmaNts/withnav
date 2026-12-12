import { useMemo } from "react"
import { BellIcon, CheckIcon, ClockIcon, DiamondIcon, FlowArrowIcon, LightningIcon, ListBulletsIcon, MagnifyingGlassIcon, PlusIcon, QuestionIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { colorOf, nameOf } from "./persona"
import type { GraphNode, RunDetail } from "./api"
import { CARD_WIDTH, layoutGraph, objectValue, type ObjectValue, type RunTrace, type WorkflowGraph } from "./workflow-graph"

const KINDS = new Map([
  ["trigger", { label: "Déclencheur", icon: LightningIcon, tone: "text-info", idle: "Démarre l’exécution" }],
  ["task", { label: "Créer", icon: PlusIcon, tone: "text-ok", idle: "Crée une tâche" }],
  ["output", { label: "Sortie", icon: ListBulletsIcon, tone: "text-accent-text", idle: "Écrit des valeurs" }],
  ["decide", { label: "Décider", icon: DiamondIcon, tone: "text-accent-text", idle: "Choisit une branche" }],
  ["ask", { label: "Vous demander", icon: QuestionIcon, tone: "text-warn", idle: "Attend votre réponse" }],
  ["find_tasks", { label: "Chercher", icon: MagnifyingGlassIcon, tone: "text-sub", idle: "Cherche des tâches" }],
  ["wait", { label: "Attendre", icon: ClockIcon, tone: "text-muted-foreground", idle: "Attend" }],
  ["schedule", { label: "Planifier", icon: BellIcon, tone: "text-sub", idle: "Planifie un rappel" }],
])
export const kindOf = (kind: string) => KINDS.get(kind) ?? { label: "Étape", icon: FlowArrowIcon, tone: "text-muted-foreground", idle: "Étape du workflow" }

export function PersonaMark({ persona, dotOnly }: { persona: string; dotOnly?: boolean }) {
  const label = nameOf(persona)
  return <span className="inline-flex min-w-0 shrink items-center gap-1.5" title={label}>
    <i aria-hidden className="size-2 shrink-0 rounded-full" style={{ background: colorOf(persona) }} />
    <span className={dotOnly ? "sr-only" : "truncate"}>{label}</span>
  </span>
}

export function nodeTitle(node: GraphNode) {
  return node.kind === "trigger" ? node.label || "Aucun événement abonné" : node.id
}

export function nodeDescription(node: GraphNode, step: ObjectValue | undefined) {
  if (node.kind === "trigger") return node.label ? "Événement auquel le workflow est abonné" : "Ne démarre pas sur un événement"
  const question = objectValue(step?.[node.kind])?.question
  return typeof question === "string" ? question : node.label
}

export function nodeRunStatus(node: GraphNode, trace: RunTrace, run: RunDetail | undefined) {
  if (!trace || !run) return null
  if (!trace.reached.has(node.id)) return run.truncated ? "Non visible dans le chemin enregistré" : "Pas dans le chemin enregistré"
  const last = run.path.at(-1)
  if (last?.node_id === node.id && ["running", "waiting"].includes(run.state)) return "Dernière étape enregistrée"
  return node.kind === "trigger" ? "Événement reçu" : "Étape enregistrée"
}

export function WorkflowCanvas({ id, graph, steps, persona, selected, onSelect, zoom, trace, run }: {
  id: string; graph: WorkflowGraph; steps: Map<string, ObjectValue>; persona?: string; selected: string | null
  onSelect: (node: string) => void; zoom: number; trace: RunTrace; run?: RunDetail
}) {
  const { nodes, wires, width, height } = useMemo(() => layoutGraph(graph, steps), [graph, steps])
  return (
    <div className="wf-plane" data-graph-width={width} data-graph-height={height} style={{ width: Math.ceil(width * zoom), height: Math.ceil(height * zoom) }}>
      <div aria-label={`Graphe de ${id}`} className="wf-world" style={{ width, height, transform: `scale(${zoom})` }}>
        <svg aria-hidden className="wf-wires" width={width} height={height}>
          {wires.map(({ edge, d }, i) => <path key={i} d={d} data-edge-from={edge.from} data-edge-to={edge.to}
            data-edge-label={edge.label} data-trace={trace?.wires.has(edge) ? "taken" : trace ? "off" : undefined} />)}
        </svg>
        {nodes.map((node) => {
          const kind = kindOf(node.kind)
          const status = nodeRunStatus(node, trace, run)
          const reached = trace?.reached.has(node.id)
          const last = reached && run?.path.at(-1)?.node_id === node.id && ["waiting", "running"].includes(run.state)
          const duration = run?.path.findLast((step) => step.node_id === node.id)?.duration_ms
          const title = nodeTitle(node)
          return (
            <button key={node.id} type="button" aria-pressed={selected === node.id} aria-label={`${kind.label} : ${title}${status ? `. ${status}` : ""}`}
              data-node-id={node.id} data-node-kind={node.kind} data-trace={last ? "last" : reached ? "reached" : trace ? "off" : undefined}
              onClick={() => onSelect(node.id)} className="wf-node" style={{ left: node.x, top: node.y, width: CARD_WIDTH, height: node.height }}>
              {node.incoming && <span aria-hidden className="wf-inlet" />}
              <span className="wf-node-header">
                <span className={cn("wf-kind", kind.tone)}><kind.icon aria-hidden />{kind.label}</span>
                {persona && <span className="wf-node-persona"><PersonaMark persona={persona} /></span>}
              </span>
              <span className="wf-node-body">
                <span className="truncate font-medium" title={title}>{title}</span>
                <span className="line-clamp-2 text-[11.5px] leading-snug text-muted-foreground [overflow-wrap:anywhere]">{nodeDescription(node, steps.get(node.id))}</span>
              </span>
              <span className="wf-node-strip">
                {reached && <CheckIcon aria-hidden className="size-3 shrink-0" />}
                <span title={status ?? kind.idle} className="truncate">{status ?? kind.idle}</span>
                {reached && duration !== undefined && <span className="ml-auto shrink-0 font-mono">{duration} ms</span>}
              </span>
              {node.ports.map((port, i) => <span key={i} className="wf-port" data-taken={!!port.edge && trace?.wires.has(port.edge)}>
                <span className="truncate" title={port.label}>{port.label}</span>{port.to !== undefined && <i aria-hidden />}
              </span>)}
            </button>
          )
        })}
      </div>
    </div>
  )
}
