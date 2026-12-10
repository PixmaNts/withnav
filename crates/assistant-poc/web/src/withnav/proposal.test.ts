import { describe, expect, it } from "vitest"
import { approvable, proposalOf, replacedCalls } from "./proposal"
import type { ToolCall } from "./reducer"

const call = (id: string, out: object | string, status: ToolCall["status"] = "ok", name = "mcp__poc__workflow_propose"): ToolCall =>
  ({ id, name, args: {}, status, output: typeof out === "string" ? out : JSON.stringify(out) })
const P = { explanation: "", workflow: { id: "w", name: "n", kind: "invoice", schema: null, steps: [] }, errors: [] }

describe("proposal statuses and replaces", () => {
  it("reads invalid and replaces, and never approves anything but a clean pending proposal", () => {
    expect(proposalOf(call("a", { ...P, proposal_id: 2, status: "invalid", replaces: 1 }))).toMatchObject({ status: "invalid", replaces: 1 })
    expect(approvable(proposalOf(call("a", { ...P, proposal_id: 2, status: "invalid" }))!)).toBe(false)
    expect(approvable(proposalOf(call("a", { ...P, proposal_id: 2, status: "weird" }))!)).toBe(false)
    expect(approvable(proposalOf(call("a", { ...P, proposal_id: 2, status: "pending" }))!)).toBe(true)
    for (const r of ["1", 1.5, -1, null, {}, Number.MAX_SAFE_INTEGER + 2, 2]) expect(proposalOf(call("a", { ...P, proposal_id: 2, status: "pending", replaces: r }))!.replaces).toBeNull()
  })

  it("marks only the nearest earlier card a confirmed replacement names", () => {
    const list = [
      call("c1", { ...P, proposal_id: 1, status: "pending" }),
      call("c2", { ...P, proposal_id: 1, status: "pending" }),
      call("x", { ...P, proposal_id: 9, status: "pending", replaces: 1 }, "error"),
      call("y", { ...P, proposal_id: 9, status: "pending", replaces: 1 }, "ok", "mcp__other__workflow_propose"),
      call("c3", { ...P, proposal_id: 2, status: "invalid", replaces: 1 }),
      call("c4", { ...P, proposal_id: 3, status: "pending", replaces: 1 }),
      call("c5", { ...P, proposal_id: 4, status: "pending", replaces: 7 }),
    ]
    expect([...replacedCalls(list)]).toEqual(["c2"])
    expect([...replacedCalls([...list].reverse())]).toEqual([]) // a replacement seen before its target collapses nothing
  })
})
