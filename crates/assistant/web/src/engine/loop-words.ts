import { allSteps } from "./definition"

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v)

export const LOOP_LIMITS = "Une seule boucle par workflow, avec un corps exécuté une fois par élément, dans l’ordre, et au plus le maximum indiqué. Après la boucle, les résultats des étapes directes du corps sont disponibles sous forme de listes ordonnées."

type LoopKind = "task.create" | "task.find" | "task.update" | "if" | "transform" | "decide" | "ask" | "tool"
const LOOP_KIND_ORDER: LoopKind[] = ["tool", "decide", "ask", "transform", "if", "task.create", "task.find", "task.update"]
const LOOP_KIND_TEXT: Record<LoopKind, { actions: [string, string]; totals: [string, string] }> = {
  "task.create": { actions: ["1 tâche créée", "tâches créées"], totals: ["1 tâche créée", "tâches créées"] },
  "task.find": { actions: ["1 recherche de tâche", "recherches de tâche"], totals: ["1 recherche de tâche", "recherches de tâche"] },
  "task.update": { actions: ["1 mise à jour de tâche", "mises à jour de tâche"], totals: ["1 mise à jour de tâche", "mises à jour de tâche"] },
  "if": { actions: ["1 condition", "conditions"], totals: ["1 condition", "conditions"] },
  transform: { actions: ["1 transformation de données", "transformations de données"], totals: ["1 transformation de données", "transformations de données"] },
  decide: { actions: ["1 décision par modèle (facturable)", "décisions par modèle (facturables)"], totals: ["1 décision", "décisions"] },
  ask: {
    actions: [
      "1 question pour vous (le corps attend votre réponse : une question par élément, dans l’ordre)",
      "questions pour vous (le corps attend votre réponse à une question à chaque fois, dans l’ordre)",
    ],
    totals: ["1 question", "questions"],
  },
  tool: { actions: ["1 appel d’outil MCP (action externe)", "appels d’outil MCP (actions externes)"], totals: ["1 appel d’outil", "appels d’outil"] },
}

function loopStepKind(step: unknown): LoopKind | undefined {
  if (!isObject(step)) return undefined
  if ("tool" in step) return "tool"
  if ("decide" in step) return "decide"
  if ("ask" in step) return "ask"
  if ("transform" in step) return "transform"
  if ("if" in step) return "if"
  const task = isObject(step.task) ? step.task : undefined
  if (!task) return undefined
  if ("create" in task) return "task.create"
  if ("find" in task) return "task.find"
  if ("update" in task) return "task.update"
  return undefined
}

const joinFr = (items: string[]) =>
  items.length <= 1 ? items.join("") : `${items.slice(0, -1).join(", ")} et ${items[items.length - 1]}`

/** What each kind of step of a loop's body, at any depth, repeats per element, and in all at most. */
function loopCounts(body: unknown, max: unknown): { per: string; most: string } {
  const counts = new Map<LoopKind, number>()
  for (const step of allSteps(body)) {
    const kind = loopStepKind(step)
    if (kind) counts.set(kind, (counts.get(kind) ?? 0) + 1)
  }
  const kinds = LOOP_KIND_ORDER.filter((kind) => counts.has(kind))
  const limit = typeof max === "number" && Number.isSafeInteger(max) && max > 0 ? max : undefined
  const per = kinds.map((kind) => {
    const count = counts.get(kind)!
    const [one, many] = LOOP_KIND_TEXT[kind].actions
    return count === 1 ? one : `${count} ${many}`
  })
  const totals = kinds.map((kind) => {
    const total = counts.get(kind)! * (limit ?? 1)
    const [one, many] = LOOP_KIND_TEXT[kind].totals
    return total === 1 ? one : `${total} ${many}`
  })
  const perSentence = per.length > 0 ? `Par élément : ${per.join(", ")}.` : ""
  // A body whose steps are not counted (one that only remembers what it saw) still has its maximum.
  const maxSentence = limit !== undefined
    ? `Au plus ${limit} ${limit === 1 ? "élément" : "éléments"}${totals.length > 0 ? `, donc au plus ${joinFr(totals)}` : ""}.`
    : ""
  return { per: perSentence, most: maxSentence }
}

/** The loop's limits, whole. */
export function loopLimits(body: unknown, max: unknown): string {
  const { per, most } = loopCounts(body, max)
  return [LOOP_LIMITS, per, most].filter(Boolean).join(" ")
}

/** The most a loop can do in one run, in one sentence; « » when its maximum is unreadable. */
export const loopTotals = (body: unknown, max: unknown) => loopCounts(body, max).most
