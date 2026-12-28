import { cardPosition, type Point, type Positions } from "./workflow-graph"
import { objectValue } from "../json"

export const positionKey = (id: string, version?: number, hash?: string) =>
  version === undefined && !hash ? null : `withnav:workflow-layout:${JSON.stringify([id, version, hash])}`

export function readPositions(key: string | null): Positions {
  const positions = new Map<string, Point>()
  if (!key) return positions
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(key) ?? "[]")
    if (!Array.isArray(raw)) return positions
    for (const entry of raw) {
      if (!Array.isArray(entry) || typeof entry[0] !== "string") continue
      const point = objectValue(entry[1])
      if (typeof point?.x === "number" && Number.isFinite(point.x) && typeof point.y === "number" && Number.isFinite(point.y)) {
        positions.set(entry[0], cardPosition({ x: point.x, y: point.y }))
      }
    }
  } catch { /* A blocked store or unreadable layout does not prevent use of the default canvas. */ }
  return positions
}

export function writePositions(key: string | null, positions: Positions) {
  if (!key) return
  try {
    if (positions.size) localStorage.setItem(key, JSON.stringify([...positions]))
    else localStorage.removeItem(key)
  } catch { /* Keep positions available in the open canvas when saving is unavailable. */ }
}
