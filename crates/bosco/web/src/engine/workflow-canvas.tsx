import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent, type RefObject } from "react"
import { ArrowsSplitIcon, BellIcon, CheckIcon, CheckSquareIcon, ClockIcon, CodeIcon, DiamondIcon, FlowArrowIcon, LightningIcon, ListBulletsIcon, MagnifyingGlassIcon, PlugsConnectedIcon, PlusIcon, QuestionIcon, RobotIcon, WarningCircleIcon, ArrowCounterClockwiseIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { colorOf, nameOf } from "./persona"
import { causeCode, failureDetail, stepFailureWords, type GraphNode, type RunDetail } from "./api"
import { branchWords, CARD_WIDTH, cardPosition, layoutGraph, takenBranch, type CanvasLayout, type ObjectValue, type Point, type Positions, type RunTrace, type WorkflowGraph } from "./workflow-graph"
import { objectValue } from "../json"
import { callsNative } from "./workflow-tool-text"

const KINDS = new Map([
  ["trigger", { label: "Déclencheur", icon: LightningIcon, tone: "text-info", idle: "Démarre l’exécution" }],
  ["task", { label: "Créer", icon: PlusIcon, tone: "text-ok", idle: "Crée une tâche" }],
  ["output", { label: "Sortie", icon: ListBulletsIcon, tone: "text-accent-text", idle: "Écrit des valeurs" }],
  ["agent", { label: "Persona", icon: RobotIcon, tone: "text-accent-text", idle: "Demande une réponse au persona" }],
  ["tool", { label: "Outil MCP", icon: PlugsConnectedIcon, tone: "text-info", idle: "Appelle un outil MCP" }],
  ["transform", { label: "Transformer", icon: CodeIcon, tone: "text-accent-text", idle: "Transforme des données" }],
  ["if", { label: "Condition", icon: ArrowsSplitIcon, tone: "text-accent-text", idle: "Choisit une suite" }],
  ["loop", { label: "Boucle", icon: ArrowCounterClockwiseIcon, tone: "text-info", idle: "Répète pour chaque élément" }],
  ["decide", { label: "Décider", icon: DiamondIcon, tone: "text-accent-text", idle: "Choisit une branche" }],
  ["ask", { label: "Vous demander", icon: QuestionIcon, tone: "text-warn", idle: "Attend votre réponse" }],
  ["find_tasks", { label: "Chercher", icon: MagnifyingGlassIcon, tone: "text-sub", idle: "Cherche des tâches" }],
  ["seen", { label: "Mémoire", icon: CheckSquareIcon, tone: "text-sub", idle: "Retient ou vérifie une clé" }],
  ["wait", { label: "Attendre", icon: ClockIcon, tone: "text-muted-foreground", idle: "Attend" }],
  ["schedule", { label: "Planifier", icon: BellIcon, tone: "text-sub", idle: "Attend une date" }],
  ["call", { label: "Appeler", icon: LightningIcon, tone: "text-info", idle: "Appelle un autre workflow" }],
])
const NATIVE_TOOL = { label: "Outil natif", icon: MagnifyingGlassIcon, tone: "text-info", idle: "Lit avec un outil natif" }
export const kindOf = (kind: string, step?: ObjectValue) => (kind === "tool" && callsNative(step) ? NATIVE_TOOL : KINDS.get(kind)) ?? { label: "Étape", icon: FlowArrowIcon, tone: "text-muted-foreground", idle: "Étape du workflow" }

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
  if (node.kind === "trigger" && node.label.startsWith("kanban.owner_done@1")) return "Tâche : une seule exécution quand vous la terminez"
  if (node.kind === "trigger" && node.label.startsWith("clock.cron@1")) return "Horloge : une exécution à chaque occurrence de la planification"
  if (node.kind === "trigger") return node.label.startsWith("clock.once@1") ? "Horloge : une seule exécution à cet instant"
    : node.label ? "Événement auquel le workflow est abonné" : "Ne démarre pas sur un événement"
  if (node.kind === "loop") {
    const loop = objectValue(step?.loop)
    const count = Array.isArray(loop?.do) ? loop.do.length : 0
    return `Pour chaque élément de ${String(loop?.over ?? "?")}, répète ${count} ${count === 1 ? "étape" : "étapes"} (maximum ${String(loop?.max ?? "?")})`
  }
  if (node.kind === "transform") {
    const transform = objectValue(step?.transform)
    const args = transform && objectValue(transform.arguments)
    if (args) return `N1 : ${Object.keys(args).length ? Object.keys(args).join(", ") : "aucune donnée"}`
    const program = transform?.program
    return typeof program === "string" && program.split("\n")[0].length <= 80 ? program.split("\n")[0] : "Transformation N1"
  }
  if (node.kind === "seen") {
    const seen = objectValue(step?.seen)
    const set = typeof seen?.set === "string" ? seen.set : "?"
    return seen?.mode === "add" ? `Ajoute une clé dans « ${set} »` : `Vérifie une clé dans « ${set} »`
  }
  const question = objectValue(step?.[node.kind])?.question
  return typeof question === "string" ? question : node.label
}

/**
 * What an MCP call's effect means, by its state. `sent` is only that an answer came back: the step succeeded only if
 * the run then went past it with the declared result.
 */
export const TOOL_EFFECT: Record<string, string> = {
  intent: "appel prévu, pas encore envoyé",
  dispatching: "appel en cours d’envoi",
  sent: "appel envoyé, une réponse est revenue",
  failed: "appel échoué : le serveur l’a rejeté ou a répondu en erreur",
  refused: "appel refusé avant l’envoi : rien n’est parti",
  unknown: "issue inconnue : l’appel a pu agir ; l’exécution est arrêtée et l’appel ne sera jamais renvoyé",
}

/** Why a run ended at a persona step without an answer, by its failure cause; the step itself records nothing. */
const AGENT_FAILURE: Record<string, string> = {
  failure: "l’étape a échoué (réponse vide, incomplète ou trop longue, ou données non transmises)",
  outside_service_unavailable: "le persona n’a pas pu être joint",
  revoked: "cette version ne s’exécute plus",
  timeout: "délai dépassé",
}

/** The latest effect a run recorded at `node`, for a tool step. */
export const toolEffect = (node: GraphNode, trace: RunTrace, run: RunDetail | undefined) =>
  node.kind === "tool" && trace && run ? run.effects.findLast((effect) => effect.node_id === node.id) : undefined

/** Why a `fetch` was refused its address, first or after a redirect, and what would allow it. */
export const neededRule = (rule: string) => `Adresse refusée : il faut une règle écrite « fetch ${rule} »`

export function nodeRunStatus(node: GraphNode, trace: RunTrace, run: RunDetail | undefined) {
  if (!trace || !run) return null
  // Said first: the run's cause and the refused call read the same for any other refusal.
  if (run.right_withdrawn === node.id) return "Refusé : vous avez retiré le droit de cet appel"
  const checkpoint = run.path.findLast((step) => step.node_id === node.id)
  if (checkpoint?.failure) return `Échec : ${stepFailureWords(checkpoint.failure)}${failureDetail(checkpoint.failure, run.failure_cause)}`
  const effect = toolEffect(node, trace, run)
  if (effect?.needed_rule) return neededRule(effect.needed_rule)
  if (effect) {
    if (effect.state === "sent") {
      if (trace.reached.has(node.id)) return effect.text_truncated ? "Appel envoyé, texte coupé à la taille déclarée" : "Appel envoyé, résultat enregistré"
      if (["failed", "timed_out", "stopped"].includes(run.state)) return "Appel envoyé, réponse inutilisable : l’étape a échoué"
    }
    // A call that got no answer from its service: the workflow is not at fault, and the run does not count as a failure.
    if (effect.state === "failed" && trace.stopped === node.id && run.failure_cause === "outside_service_unavailable") return "Service extérieur indisponible : l’étape n’a pas eu de réponse"
    const words = TOOL_EFFECT[effect.state] ?? `appel : ${effect.state}`
    return words[0].toUpperCase() + words.slice(1)
  }
  if (trace.stopped === node.id && node.kind === "agent") {
    const cause = run.failure_cause && AGENT_FAILURE[causeCode(run.failure_cause)!]
    return `Aucune réponse enregistrée${run.state === "timed_out" ? " : délai dépassé" : cause ? ` : ${cause}` : ""}`
  }
  if (trace.stopped === node.id) {
    const where = run.state === "timed_out" ? "Délai dépassé à cette étape" : "Échec à cette étape"
    return node.kind === "if" ? `${where} : aucune branche prise` : where
  }
  if (!trace.reached.has(node.id)) return run.truncated ? "Non visible dans le chemin enregistré" : "Pas dans le chemin enregistré"
  const last = run.path.at(-1)
  if (last?.node_id === node.id && ["running", "waiting"].includes(run.state)) return "Dernière étape enregistrée"
  if (node.kind === "if") {
    const taken = takenBranch(trace, node.id)
    return taken ? `Branche prise : ${branchWords(node.kind, taken)}` : "Branche non visible dans le chemin enregistré"
  }
  if (node.kind === "agent") return "Réponse enregistrée"
  if (node.kind === "transform") return "Transformation enregistrée"
  if (node.kind === "trigger") return node.label.startsWith("clock.once@1") ? "Instant atteint"
    : node.label.startsWith("clock.cron@1") ? "Occurrence atteinte"
    : node.label.startsWith("kanban.owner_done@1") ? "Tâche terminée par vous" : "Événement reçu"
  return "Étape enregistrée"
}

type Drag = { id: string; pointer: number; start: Point; client: Point; offset: Point; point?: Point }
const DRAG_THRESHOLD = 5
const EDGE = 32
const edgeScroll = (n: number, size: number) => n < EDGE ? -Math.ceil(Math.min(18, (EDGE - n) / 2))
  : n > size - EDGE ? Math.ceil(Math.min(18, (n - size + EDGE) / 2)) : 0
const arrowDelta = new Map([["ArrowLeft", [-1, 0]], ["ArrowRight", [1, 0]], ["ArrowUp", [0, -1]], ["ArrowDown", [0, 1]]])

export function WorkflowCanvas({ id, graph, steps, persona, selected, onSelect, zoom, trace, run, layout, positions, move, viewport, movable }: {
  id: string; graph: WorkflowGraph; steps: Map<string, ObjectValue>; persona?: string; selected: string | null
  onSelect: (node: string) => void; zoom: number; trace: RunTrace; run?: RunDetail
  layout: CanvasLayout; positions: Positions; move: (id: string, point: Point) => void; viewport: RefObject<HTMLDivElement | null>; movable: boolean
}) {
  const drag = useRef<Drag | null>(null)
  const frame = useRef(0)
  const revealFrame = useRef(0)
  const suppressClick = useRef(false)
  const [preview, setPreview] = useState<{ id: string; point: Point }>()
  useEffect(() => () => { cancelAnimationFrame(frame.current); cancelAnimationFrame(revealFrame.current) }, [])
  const place = (active: Drag, scroll = false) => {
    const element = viewport.current
    if (!element) return
    const rect = element.getBoundingClientRect()
    const x = active.client.x - rect.left, y = active.client.y - rect.top
    if (scroll) {
      element.scrollLeft += edgeScroll(x, element.clientWidth)
      element.scrollTop += edgeScroll(y, element.clientHeight)
    }
    const point = cardPosition({
      x: (element.scrollLeft + Math.min(element.clientWidth, Math.max(0, x))) / zoom - active.offset.x,
      y: (element.scrollTop + Math.min(element.clientHeight, Math.max(0, y))) / zoom - active.offset.y,
    })
    if (point.x === active.point?.x && point.y === active.point.y) return
    active.point = point
    setPreview({ id: active.id, point })
  }
  const loop = () => {
    if (!drag.current?.point) return
    place(drag.current, true)
    frame.current = requestAnimationFrame(loop)
  }
  const start = (event: PointerEvent<HTMLButtonElement>, node: Point & { id: string }) => {
    if (!movable || event.button !== 0 || event.isPrimary === false || drag.current || !viewport.current) return
    const view = viewport.current
    const rect = view.getBoundingClientRect()
    const client = { x: event.clientX, y: event.clientY }
    suppressClick.current = false
    event.currentTarget.setPointerCapture?.(event.pointerId)
    drag.current = { id: node.id, pointer: event.pointerId, start: client, client, offset: {
      x: (client.x - rect.left + view.scrollLeft) / zoom - node.x,
      y: (client.y - rect.top + view.scrollTop) / zoom - node.y,
    } }
  }
  const track = (event: PointerEvent<HTMLButtonElement>) => {
    const active = drag.current
    if (!active || event.pointerId !== active.pointer) return
    active.client = { x: event.clientX, y: event.clientY }
    if (!active.point && Math.hypot(active.client.x - active.start.x, active.client.y - active.start.y) < DRAG_THRESHOLD) return
    const began = !active.point
    place(active)
    if (began) frame.current = requestAnimationFrame(loop)
  }
  const end = (event: PointerEvent<HTMLButtonElement>, commit: boolean) => {
    const active = drag.current
    if (!active || event.pointerId !== active.pointer) return
    if (commit && active.point) track(event)
    drag.current = null
    cancelAnimationFrame(frame.current)
    suppressClick.current = !!active.point
    if (active.point && commit) move(active.id, active.point)
    setPreview(undefined)
  }
  const moveWithKeys = (event: KeyboardEvent<HTMLButtonElement>, node: Point & { id: string }) => {
    const delta = arrowDelta.get(event.key)
    if (!movable || !delta || drag.current || event.altKey || event.ctrlKey || event.metaKey) return
    event.preventDefault()
    event.stopPropagation()
    const step = event.shiftKey ? 2 : 16
    move(node.id, cardPosition({ x: node.x + delta[0] * step, y: node.y + delta[1] * step }))
    const element = event.currentTarget
    cancelAnimationFrame(revealFrame.current)
    revealFrame.current = requestAnimationFrame(() => element.scrollIntoView?.({ block: "nearest", inline: "nearest" }))
  }
  const { nodes, wires, width, height } = preview ? layoutGraph(graph, steps, new Map(positions).set(preview.id, preview.point)) : layout
  return (
    <div className="wf-plane" data-graph-width={width} data-graph-height={height} style={{ width: Math.ceil(width * zoom), height: Math.ceil(height * zoom) }}>
      <div aria-label={`Graphe de ${id}`} className="wf-world" style={{ width, height, transform: `scale(${zoom})` }}>
        <svg aria-hidden className="wf-wires" width={width} height={height}>
          {wires.map(({ edge, d }, i) => <path key={i} d={d} data-edge-from={edge.from} data-edge-to={edge.to}
            data-edge-label={edge.label} data-loop-edge={edge.label === "each" ? "iteration" : undefined} data-trace={trace?.wires.has(edge) ? "taken" : trace ? "off" : undefined} />)}
        </svg>
        {nodes.map((node) => {
          const kind = kindOf(node.kind, steps.get(node.id))
          const status = nodeRunStatus(node, trace, run)
          const reached = trace?.reached.has(node.id)
          const failure = run?.path.findLast((step) => step.node_id === node.id)?.failure
          const stopped = trace?.stopped === node.id || !!failure
          const effect = toolEffect(node, trace, run)
          const taken = takenBranch(trace, node.id)
          const last = reached && run?.path.at(-1)?.node_id === node.id && ["waiting", "running"].includes(run.state)
          const duration = run?.path.findLast((step) => step.node_id === node.id)?.duration_ms
          const title = nodeTitle(node)
          return (
            <button key={node.id} type="button" aria-pressed={selected === node.id} aria-label={`${kind.label} : ${title}${status ? `. ${status}` : ""}`}
               data-node-id={node.id} data-node-kind={node.kind} data-trace={stopped ? "stopped" : last ? "last" : reached ? "reached" : trace ? "off" : undefined}
               data-failure={failure}
              aria-describedby={movable ? "wf-move-help" : undefined}
              data-effect={effect?.state}
              data-movable={movable} data-dragging={preview?.id === node.id}
              onPointerDown={(event) => start(event, node)} onPointerMove={track}
              onPointerUp={(event) => end(event, true)} onPointerCancel={(event) => end(event, false)} onLostPointerCapture={(event) => end(event, false)}
              onKeyDown={(event) => moveWithKeys(event, node)}
              onClick={(event) => { if (!suppressClick.current || event.detail === 0) onSelect(node.id); suppressClick.current = false }}
              className="wf-node" style={{ left: node.x, top: node.y, width: CARD_WIDTH, height: node.height }}>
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
                {stopped || ["failed", "refused", "unknown"].includes(effect?.state ?? "") ? <WarningCircleIcon aria-hidden className="size-3 shrink-0" /> : reached && <CheckIcon aria-hidden className="size-3 shrink-0" />}
                <span title={status ?? kind.idle} className="truncate">{status ?? kind.idle}</span>
                {reached && duration !== undefined && <span className="ml-auto shrink-0 font-mono">{duration} ms</span>}
              </span>
              {node.ports.map((port, i) => {
                const words = branchWords(node.kind, port.label, steps.get(node.id))
                const route = !taken ? undefined : port.label === taken ? "taken" : "skipped"
                return <span key={i} className="wf-port" data-port-label={port.label} data-route={route} data-taken={route === "taken" || (!!port.edge && trace?.wires.has(port.edge))}>
                  {route === "taken" && <CheckIcon aria-hidden className="size-3 shrink-0" />}
                  <span className="truncate" title={words === port.label ? port.label : `${words} (${port.label})`}>{words}</span>{port.to !== undefined && <i aria-hidden />}
                </span>
              })}
            </button>
          )
        })}
      </div>
    </div>
  )
}
