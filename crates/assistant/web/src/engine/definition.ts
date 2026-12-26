import type { EngineCard } from "./api"
import { armsOf, objectValue, type ObjectValue } from "./workflow-graph"

/** A parsed definition text. Every question a card asks of it starts from this; null is unreadable. */
export type Definition = {
  root: ObjectValue
  /** Every step of `root.steps`, at any depth. */
  steps: unknown[]
  /** What it subscribes to, as written. */
  starts: unknown[]
  persona?: string
}

export function parseDefinition(text: string | undefined): Definition | null {
  let root: ObjectValue | undefined
  try { root = objectValue(JSON.parse(text ?? "")) } catch { return null }
  if (!root) return null
  return { root, steps: allSteps(root.steps), starts: Array.isArray(root.subscribe) ? root.subscribe : [],
    persona: typeof root.persona === "string" ? root.persona : undefined }
}

/** Every step of a definition's blocks, at any depth, each before the steps its branches hold. */
export function allSteps(steps: unknown, found: unknown[] = []): unknown[] {
  for (const step of Array.isArray(steps) ? steps : []) {
    found.push(step)
    const read = objectValue(step)
    if (read) for (const [, block] of armsOf(read)) allSteps(block, found)
  }
  return found
}

/** A card with its proposed definition and the one it replaces, each parsed. */
export type CardReading = { card: EngineCard; proposed: Definition | null; base: Definition | null }

export const cardDefinitions = (card: EngineCard): CardReading =>
  ({ card, proposed: parseDefinition(card.change?.definition), base: parseDefinition(card.change?.base_definition) })
