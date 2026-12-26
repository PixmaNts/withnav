import type { GraphEdge, GraphNode, RunDetail, WorkflowDetail } from "./api"

export type WorkflowGraph = NonNullable<WorkflowDetail["graph"]>
export type ObjectValue = Record<string, unknown>
export const objectValue = (value: unknown): ObjectValue | undefined =>
  value !== null && typeof value === "object" && !Array.isArray(value) ? value as ObjectValue : undefined

/**
 * The blocks a step branches into, by branch name, in the order the engine draws them: the one answer the graph, the
 * cards and the page's checks read. A step the engine accepts is of one kind. One that mixes several gives the
 * branches of all of them, so a call hidden under a second kind is still checked and listed.
 */
export function armsOf(step: ObjectValue): [string, unknown][] {
  const arms: [string, unknown][] = []
  if ("if" in step || "then" in step || "else" in step) arms.push(["then", step.then], ["else", step.else])
  const ask = objectValue(step.ask)
  const loop = objectValue(step.loop)
  const find = objectValue(step.find_tasks)
  arms.push(...[objectValue(objectValue(step.decide)?.answers), objectValue(ask?.on_answer)].flatMap((branches) => Object.entries(branches ?? {})))
  if (ask && "on_refused" in ask) arms.push(["on_refused", ask.on_refused])
  if (loop) arms.push(["each", loop.do])
  if (find) arms.push(...["none", "one", "several"].filter((key) => key in find).map((key): [string, unknown] => [key, find[key]]))
  return arms
}

export function definitionSteps(definition: ObjectValue | undefined) {
  const byId = new Map<string, ObjectValue>()
  const block = (steps: unknown) => {
    if (!Array.isArray(steps)) return
    for (const value of steps) {
      const step = objectValue(value)
      if (!step || typeof step.id !== "string") continue
      byId.set(step.id, step)
      for (const [, arm] of armsOf(step)) block(arm)
    }
  }
  block(definition?.steps)
  return byId
}

/**
 * Where a step sits in the definition: the branches that contain it, outermost first, and the
 * branching step it follows in its own block, whichever branch that step took.
 */
export type Place = { within: { step: string; branch: string }[]; after?: string }
export function definitionPlaces(definition: ObjectValue | undefined) {
  const places = new Map<string, Place>()
  const block = (steps: unknown, within: Place["within"]) => {
    if (!Array.isArray(steps)) return
    let previous: ObjectValue | undefined
    for (const value of steps) {
      const step = objectValue(value)
      if (!step || typeof step.id !== "string") continue
      const arms = armsOf(step)
      places.set(step.id, { within, after: previous && armsOf(previous).length ? previous.id as string : undefined })
      for (const [branch, arm] of arms) block(arm, [...within, { step: step.id, branch }])
      previous = step
    }
  }
  block(definition?.steps, [])
  return places
}

const IF_BRANCH: Record<string, string> = { then: "si vrai", else: "sinon" }
const FIND_BRANCH: Record<string, string> = { none: "aucune", one: "une seule", several: "plusieurs" }
/** A branch as the owner reads it: an `if` step's `then` and `else` or a `find_tasks` step's routes in words, any other branch by its own name. */
export const branchWords = (kind: string | undefined, branch: string, step?: ObjectValue) =>
  objectValue(step?.ask)?.choose ? (branch === "chosen" ? "un choisi" : "aucun")
  : kind === "if" ? IF_BRANCH[branch] ?? branch : kind === "find_tasks" ? FIND_BRANCH[branch] ?? branch : branch

type Port = { label: string; to?: string; edge?: GraphEdge }
export function portsOf(node: GraphNode, edges: GraphEdge[], step: ObjectValue | undefined): Port[] {
  const ports: Port[] = edges.filter((edge) => edge.from === node.id).map((edge) => ({ label: edge.label ?? "Suite", to: edge.to, edge }))
  // A branch with no step and nothing after it has no edge: it still shows, as the end of the path.
  for (const [label] of step ? armsOf(step) : []) if (!ports.some((port) => port.label === label)) ports.push({ label })
  return ports
}

export const CARD_WIDTH = 220
const COL_GAP = 64, ROW_GAP = 34, MARGIN = 32
const CARD_HEIGHT = 112, PORT_HEIGHT = 23, INLET_Y = 14

export type Point = { x: number; y: number }
export type Positions = ReadonlyMap<string, Point>
const LIMIT = 12_000
const coordinate = (n: number) => Math.round(Math.min(LIMIT, Math.max(8, n)))
export const cardPosition = ({ x, y }: Point): Point => ({ x: coordinate(x), y: coordinate(y) })

export function layoutGraph(graph: WorkflowGraph, steps: Map<string, ObjectValue>, positions?: Positions) {
  const outgoing = new Map<string, GraphEdge[]>()
  const indegree = new Map(graph.nodes.map((node) => [node.id, 0]))
  const edges = graph.edges.filter(({ from, to }) => indegree.has(from) && indegree.has(to))
  for (const edge of edges) {
    indegree.set(edge.to, indegree.get(edge.to)! + 1)
    if (!outgoing.has(edge.from)) outgoing.set(edge.from, [])
    outgoing.get(edge.from)!.push(edge)
  }
  const queue = graph.nodes.filter((node) => indegree.get(node.id) === 0).map((node) => node.id)
  const depth = new Map(queue.map((id) => [id, 0]))
  const placed = new Set<string>()
  // A join is placed after its longest predecessor chain, even for edges skipping a column.
  for (const id of queue) {
    placed.add(id)
    for (const edge of outgoing.get(id) ?? []) {
      depth.set(edge.to, Math.max(depth.get(edge.to) ?? 0, depth.get(id)! + 1))
      const left = indegree.get(edge.to)! - 1
      indegree.set(edge.to, left)
      if (!left) queue.push(edge.to)
    }
  }
  const incoming = new Set(edges.map((edge) => edge.to))
  const columns = new Map<number, (GraphNode & { ports: Port[]; height: number; incoming: boolean })[]>()
  for (const node of graph.nodes) {
    const col = placed.has(node.id) ? depth.get(node.id)! : 0
    if (!columns.has(col)) columns.set(col, [])
    const ports = portsOf(node, outgoing.get(node.id) ?? [], steps.get(node.id))
    columns.get(col)!.push({ ...node, ports, incoming: incoming.has(node.id), height: CARD_HEIGHT + PORT_HEIGHT * ports.length })
  }
  const rowHeights = new Map([...columns].map(([col, nodes]) => [col, nodes.reduce((total, node) => total + node.height, 0) + ROW_GAP * (nodes.length - 1)]))
  const height = Math.max(0, ...rowHeights.values())
  const nodes = [...columns].flatMap(([col, column]) => {
    let y = MARGIN + (height - rowHeights.get(col)!) / 2
    return column.map((node) => {
      const result = { ...node, x: MARGIN + col * (CARD_WIDTH + COL_GAP), y }
      y += node.height + ROW_GAP
      const moved = positions?.get(node.id)
      return moved ? { ...result, ...moved } : result
    })
  })
  const byId = new Map(nodes.map((node) => [node.id, node]))
  const right = Math.max(0, ...nodes.map((node) => node.x + CARD_WIDTH))
  const bottom = Math.max(MARGIN, ...nodes.map((node) => node.y + node.height))
  let rails = 0
  const wires = nodes.flatMap((node) => node.ports.flatMap((port, i) => {
    const to = port.to === undefined ? undefined : byId.get(port.to)
    if (!to || !port.edge) return []
    const x1 = node.x + CARD_WIDTH, x2 = to.x
    const y1 = node.y + CARD_HEIGHT + PORT_HEIGHT * (i + 0.5), y2 = to.y + INLET_Y
    const half = COL_GAP / 2
    const m = `M ${x1} ${y1}`
    if (x2 >= x1 && x2 - x1 <= COL_GAP) {
      const bend = Math.max(12, (x2 - x1) / 2)
      return [{ edge: port.edge, d: `${m} C ${x1 + bend} ${y1} ${x2 - bend} ${y2} ${x2} ${y2}` }]
    }
    // A short branch can rejoin past an intervening card; route that wire below the cards.
    const rail = bottom + 12 + 10 * rails++
    const enter = Math.max(2, x2 - half)
    const exit = x1 + half - 2
    const corner = Math.sign(enter - exit) * 12
    return [{ edge: port.edge, d: `${m} Q ${exit} ${y1} ${exit} ${y1 + 12} V ${rail - 12} Q ${exit} ${rail} ${exit + corner} ${rail} H ${enter - corner} Q ${enter} ${rail} ${enter} ${rail - 12} V ${y2 + 12} Q ${enter} ${y2} ${x2} ${y2}` }]
  }))
  return { nodes, wires, width: right + MARGIN, height: bottom + MARGIN + 10 * rails }
}

export type CanvasLayout = ReturnType<typeof layoutGraph>

export function runTrace(graph: WorkflowGraph | undefined, workflow: WorkflowDetail, run: RunDetail | undefined) {
  if (!graph || !run || run.workflow_id !== workflow.id || run.definition_version === undefined || run.definition_version !== workflow.active_version) return
  const path = run.path.map((step) => step.node_id)
  const reached = new Set(path)
  const wires = new Set<GraphEdge>()
  const trigger = graph.nodes.find((node) => node.kind === "trigger")
  if (trigger && !reached.has(trigger.id)
    && workflow.subscriptions.some(({ kind, version }) => `${kind}@${version}` === run.event_kind)) {
    reached.add(trigger.id)
    path.unshift(trigger.id)
  }
  const byPair = new Map<string, GraphEdge[]>()
  for (const edge of graph.edges) {
    const key = JSON.stringify([edge.from, edge.to])
    const matches = byPair.get(key)
    if (matches) matches.push(edge)
    else byPair.set(key, [edge])
  }
  for (let i = 1; i < path.length; i++) {
    const candidates = byPair.get(JSON.stringify([path[i - 1], path[i]]))
    // Checkpoints alone cannot say which port was taken when two branch labels share a target.
    if (candidates?.length === 1) wires.add(candidates[0])
  }
  // A failed run stops at the step after its last checkpoint; name it only when one edge leads there.
  let stopped: string | undefined
  const last = path.at(-1)
  if (["failed", "timed_out"].includes(run.state) && !run.truncated && last) {
    const next = graph.edges.filter((edge) => edge.from === last)
    if (next.length === 1 && !reached.has(next[0].to)) stopped = next[0].to
  }
  // The branch each step took, from the edge between two checkpoints.
  const branches = new Map<string, string>()
  for (const edge of wires) if (edge.label) branches.set(edge.from, edge.label)
  // The engine records the validated decision choice on the decide checkpoint. It disambiguates
  // converging empty branches without exposing the projected input or model response.
  for (const checkpoint of run.path) {
    if (typeof checkpoint.decision === "string" && graph.nodes.some((node) => node.id === checkpoint.node_id && node.kind === "decide")
      && graph.edges.some((edge) => edge.from === checkpoint.node_id && edge.label === checkpoint.decision)) {
      branches.set(checkpoint.node_id, checkpoint.decision)
    }
  }
  // An `if` with an empty `else` as the workflow's last step has no `else` edge: the engine leads
  // that branch straight to the end. A finished run whose last checkpoint is that `if` cannot have
  // taken `then`, whose first step would have been checkpointed, so it took `else`. Only a
  // succeeded, complete path of this version says so; any other run stays unread.
  const final = run.path.at(-1)?.node_id
  const out = graph.edges.filter((edge) => edge.from === final)
  if (run.state === "succeeded" && !run.truncated && final && graph.nodes.find((node) => node.id === final)?.kind === "if"
    && out.some((edge) => edge.label === "then") && !out.some((edge) => edge.label === "else")) branches.set(final, "else")
  return { reached, wires, stopped, branches }
}

/** The branch a run took out of `node`, when its checkpoints show it. */
export const takenBranch = (trace: RunTrace, node: string) => trace?.branches.get(node)

/** Only the engine's validated decision field can identify a decide branch on this path. */
export function recordedDecision(run: RunDetail | undefined, node: string, branches: ObjectValue | undefined) {
  const choice = run?.path.filter((entry) => entry.node_id === node).at(-1)?.decision
  return typeof choice === "string" && Object.hasOwn(branches ?? {}, choice) ? choice : undefined
}

/** The current System One decoder cannot distinguish a reported zero from a missing count. */
export function decisionUsageWords(run: RunDetail | undefined, node: string) {
  const usage = run?.path.filter((entry) => entry.node_id === node).at(-1)?.usage
  const count = (value: number | null | undefined) => value == null || value === 0 ? "inconnu" : `${value} jetons`
  return `Entrée : ${count(usage?.input_tokens)} · Sortie : ${count(usage?.output_tokens)}`
}

/**
 * The branch of `from` that `to` is the first step of, from the definition. An empty branch's
 * edge leads to the step after the branching one; that common step belongs to no branch.
 */
export function branchInto(places: Map<string, Place>, from: string, to: string, label: string) {
  const inner = places.get(to)?.within.at(-1)
  return inner?.step === from && inner.branch === label
}

export type RunTrace = ReturnType<typeof runTrace>
