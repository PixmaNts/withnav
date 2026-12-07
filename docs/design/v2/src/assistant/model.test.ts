import { describe, expect, it } from "vitest"
import { INIT, items, needs, reduce, telegram, type Cmd, type State } from "./model"

const run = (...cmds: Cmd[]) => cmds.reduce<State>((s, c) => reduce(s, c), INIT)

describe("assistant model", () => {
  it("marking paid closes the decision on both surfaces and cancels the reminder", () => {
    const s = run({ type: "markPaid", via: "telegram" })
    expect(needs(s).find((n) => n.id === "pay")!.open).toBe(false)
    expect(items(s)["inv-nov"].group).toBe("done")
    expect(telegram(s).budget[0].buttons).toEqual([])
    expect(items(s)["inv-nov"].facts.find(([k]) => k === "Reminder")![1]).toMatch(/Cancelled/)
  })
  it("a late receipt attaches to a done item without reopening it", () => {
    const s = run({ type: "markPaid", via: "web" }, { type: "receipt", kind: "clear" })
    expect(items(s)["inv-nov"].group).toBe("done")
    expect(items(s)["inv-nov"].status).toBe("Done · receipt filed")
  })
  it("an ambiguous receipt is asked once and one answer closes it everywhere", () => {
    let s = run({ type: "markPaid", via: "web" }, { type: "receipt", kind: "ambiguous" })
    expect(needs(s).filter((n) => n.open).map((n) => n.id)).toContain("rcpt")
    s = reduce(s, { type: "answerReceipt", c: "canteen", via: "telegram" })
    expect(needs(s).find((n) => n.id === "rcpt")!.open).toBe(false)
    expect(reduce(s, { type: "answerReceipt", c: "after", via: "web" })).toBe(s)
  })
  it("a recovered service withdraws the approval instead of leaving a stale button", () => {
    const s = run({ type: "recover" })
    expect(needs(s).find((n) => n.id === "repair")!.open).toBe(false)
    expect(telegram(s).tech[1].buttons).toEqual([])
    expect(telegram(s).tech[1].note).toMatch(/recovered without intervention/)
  })
  it("an expired suggestion leaves Today but the watch continues", () => {
    const s = run({ type: "advance" })
    expect(items(s).bike.watch!.offer).toBe("expired")
    expect(items(s).bike.group).toBe("watching")
  })
  it("a new permission cannot be activated without the grant", () => {
    let s = run({ type: "startEdit", scn: "delete" }, { type: "chooseEdit", c: "trash" })
    expect(reduce(s, { type: "activate" })).toBe(s)
    s = reduce(s, { type: "toggleGrant" })
    expect(reduce(s, { type: "activate" }).delRule).toBe("trash")
  })
})
