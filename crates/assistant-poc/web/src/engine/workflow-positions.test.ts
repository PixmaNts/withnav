// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest"
import { positionKey, readPositions, writePositions } from "./workflow-positions"

afterEach(() => { vi.restoreAllMocks(); localStorage.clear() })

it("isolates saved positions by workflow and definition revision and resets only its own key", () => {
  const key = positionKey("a", 1, "hash")
  const other = positionKey("b", 1, "hash")
  const positions = new Map([["step", { x: 125, y: 240 }]])
  writePositions(key, positions)
  writePositions(other, positions)
  expect(readPositions(key)).toEqual(positions)
  expect(readPositions(positionKey("a", 2, "hash")).size).toBe(0)
  expect(readPositions(positionKey("a", 1, "new-hash")).size).toBe(0)
  writePositions(key, new Map())
  expect(readPositions(key).size).toBe(0)
  expect(readPositions(other)).toEqual(positions)
  expect(positionKey("unknown")).toBeNull()
})

it("ignores malformed positions and tolerates unavailable storage", () => {
  const key = positionKey("a", 1)!
  localStorage.setItem(key, '[ ["bad", {"x":1e400,"y":8}], ["step", {"x":-4,"y":20}] ]')
  expect([...readPositions(key)]).toEqual([["step", { x: 8, y: 20 }]])
  vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new DOMException("Blocked", "SecurityError") })
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new DOMException("Full", "QuotaExceededError") })
  expect(readPositions(key).size).toBe(0)
  expect(() => writePositions(key, new Map([["step", { x: 12, y: 34 }]]))).not.toThrow()
})
