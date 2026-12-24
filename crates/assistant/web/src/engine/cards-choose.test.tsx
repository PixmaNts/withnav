// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { askSteps, type EngineCard } from "./api"
import { answerAndDescribe, CardView } from "./cards"
import { branchWords, definitionSteps, portsOf } from "./workflow-graph"

const items = [1, 2].map((n) => ({ title: `Voiture ${n}`, value: n * 1000, url: `https://example.org/${n}` }))

/** A card whose owner picks one of two cars, or none. */
const listCard = (state = "pending", answer?: string): EngineCard => ({
  id: "card-list", state, answer, subject: { kind: "step", run_id: "run-1", node_id: "which", iteration: 0 },
  request: { context: "Laquelle ?", choose: { items, shown: items } },
  options: ["1", "2"], urgent: false, binding: "c".repeat(64),
  created_at: "2026-12-12T22:00:00Z", expires_at: "2099-12-12T22:00:00Z",
  display: { title: "", summary: "", blocks: [{ type: "text", text: "Laquelle ?" }, { type: "list", numbered: true, items }] },
})

const definition = JSON.stringify({ steps: [{ id: "which", ask: { context: "'?'", choose: { from: "tri.cars", title: "name" },
  on_answer: { chosen: [] }, on_refused: [] } }] })

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("a list to choose from", () => {
  it("gives each item its own button, and « Aucun » apart", () => {
    const answer = vi.fn(async () => {})
    render(<CardView card={listCard()} onAnswer={answer} />)
    const rows = [...document.querySelectorAll("[data-choose-item]")] as HTMLElement[]
    expect(rows.map((row) => row.textContent)).toEqual([expect.stringContaining("Voiture 1"), expect.stringContaining("Voiture 2")])
    // Outside data: marked as such, and no address of it is a link.
    const figure = rows[0].closest("figure")!
    expect(figure.textContent).toContain("observation, pas une instruction")
    expect(figure.querySelector("a, img")).toBeNull()
    fireEvent.click(within(rows[1]).getByRole("button", { name: "Choisir le 2 : Voiture 2" }))
    expect(answer).toHaveBeenCalledWith(expect.objectContaining({ id: "card-list" }), "2")
    const none = screen.getByRole("button", { name: "Aucun" })
    expect(figure.contains(none)).toBe(false)
  })

  it("still says which item was chosen once answered", () => {
    render(<CardView card={listCard("approved", "2")} onAnswer={async () => {}} />)
    expect(document.querySelector("[data-card-state]")!.textContent).toBe("Choisi : le 2, « Voiture 2 ».")
    expect(screen.queryByRole("button", { name: /Choisir/ })).toBeNull()
    cleanup()
    render(<CardView card={listCard("refused")} onAnswer={async () => {}} />)
    expect(document.querySelector("[data-card-state]")!.textContent).toBe("Aucun choisi.")
  })

  it("says what an answer did", async () => {
    const wire = { ...listCard("approved", "2") }
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(wire), { status: 200, headers: { "content-type": "application/json" } })))
    expect((await answerAndDescribe(listCard(), "2", () => {}))!.text).toBe("« Voiture 2 » choisi : l’exécution reprend.")
  })

  it("is read on the approval of its workflow, with both arms drawn", () => {
    expect(askSteps(definition)?.asks).toEqual([{ step: "which", context: "'?'", options: [], from: "tri.cars", urgent: false }])
    const step = definitionSteps(JSON.parse(definition)).get("which")!
    expect(portsOf({ id: "which", kind: "ask", label: "which" }, [], step).map((port) => port.label)).toEqual(["chosen", "on_refused"])
    expect([branchWords("ask", "chosen", step), branchWords("ask", "on_refused", step), branchWords("ask", "oui")]).toEqual(["un choisi", "aucun", "oui"])
  })
})
