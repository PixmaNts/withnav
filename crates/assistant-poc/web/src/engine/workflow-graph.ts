import type { GraphEdge, GraphNode, RunDetail, WorkflowDetail } from "./api"

export type WorkflowGraph = NonNullable<WorkflowDetail["graph"]>
export type ObjectValue = Record<string, unknown>
export const objectValue = (value: unknown): ObjectValue | undefined =>
  value !== null && typeof value === "object" && !Array.isArray(value) ? value as ObjectValue : undefined

export function definitionSteps(definition: ObjectValue | undefined) {
  const byId = new Map<string, ObjectValue>()
  const block = (steps: unknown) => {
    if (!Array.isArray(steps)) return
    for (const value of steps) {
      const step = objectValue(value)
      if (!step || typeof step.id !== "string") continue
      byId.set(step.id, step)
      const ask = objectValue(step.ask)
      const find = objectValue(step.find_tasks)
      for (const branches of [objectValue(objectValue(step.decide)?.answers), objectValue(ask?.on_answer)]) {
        Object.values(branches ?? {}).forEach(block)
      }
      for (const branch of [ask?.on_refused, find?.none, find?.one, find?.several]) block(branch)
    }
  }
  block(definition?.steps)
  return byId
}

type Port = { label: string; to?: string; edge?: GraphEdge }
export function portsOf(node: GraphNode, edges: GraphEdge[], step: ObjectValue | undefined): Port[] {
  const ports: Port[] = edges.filter((edge) => edge.from === node.id).map((edge) => ({ label: edge.label ?? "Suite", to: edge.to, edge }))
  const ask = objectValue(step?.ask)
  const find = objectValue(step?.find_tasks)
  const branches = [Object.keys(objectValue(objectValue(step?.decide)?.answers) ?? {}), Object.keys(objectValue(ask?.on_answer) ?? {})].flat()
  if (ask && "on_refused" in ask) branches.push("on_refused")
  if (find) branches.push(...["none", "one", "several"].filter((key) => key in find))
  for (const label of branches) if (!ports.some((port) => port.label === label)) ports.push({ label })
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
  return { reached, wires }
}

export type RunTrace = ReturnType<typeof runTrace>
