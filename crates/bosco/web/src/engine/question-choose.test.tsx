// @vitest-environment jsdom
import { act, cleanup, configure, fireEvent, render, screen, within } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import type { Reply } from "../extensions/client"
import { askSteps, type RunQuestion } from "./api"
import { parseDefinition } from "./definition"
import { QuestionBox, QuestionRow } from "./question"
import { branchWords, definitionSteps, portsOf } from "./workflow-graph"

const items = [1, 2].map((n) => ({ title: `Voiture ${n}`, value: n * 1000, url: `https://example.org/${n}` }))

/** A question whose owner picks one of two cars, or none. */
const listQuestion = (): RunQuestion => ({
  id: "question-list", state: "pending", subject: { kind: "step", run_id: "run-1", node_id: "which", iteration: 0 },
  request: { context: "Laquelle ?", choose: { items, shown: items } },
  options: ["1", "2"], binding: "c".repeat(64),
  created_at: "2026-12-12T22:00:00Z", expires_at: "2099-12-12T22:00:00Z",
  display: { title: "", summary: "", blocks: [{ type: "text", text: "Laquelle ?" }, { type: "list", numbered: true, items }] },
})

const waiting = (question: RunQuestion) => ({ id: `run:${question.id}`, from: "wf", text: "L’exécution vous demande de choisir, ou aucun.", expires_at: question.expires_at, kind: "run" as const, detail: question })
const read = (question: RunQuestion, reply: (reply: Reply) => Promise<void> = async () => {}) =>
  render(<QuestionBox q={waiting(question)} reply={reply} later={() => {}} close={() => {}} />)

const definition = JSON.stringify({ steps: [{ id: "which", ask: { context: "'?'", choose: { from: "tri.cars", title: "name" },
  on_answer: { chosen: [] }, on_refused: [] } }] })

// The box is a dialog: jsdom takes what it draws for hidden.
configure({ defaultHidden: true })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("a list to choose from", () => {
  it("gives each item its own button, and « Aucun » apart", () => {
    const answer = vi.fn(async () => {})
    read(listQuestion(), answer)
    const rows = [...document.querySelectorAll("[data-choose-item]")] as HTMLElement[]
    expect(rows.map((row) => row.textContent)).toEqual([expect.stringContaining("Voiture 1"), expect.stringContaining("Voiture 2")])
    // Outside data: marked as such, and no address of it is a link.
    const figure = rows[0].closest("figure")!
    expect(figure.textContent).toContain("observation, pas une instruction")
    expect(figure.querySelector("img")).toBeNull()
    fireEvent.click(within(rows[1]).getByRole("button", { name: "Choisir le 2 : Voiture 2" }))
    expect(answer).toHaveBeenCalledWith({ reply: "option", option: "2" })
    const none = screen.getByRole("button", { name: "Aucun" })
    expect(figure.contains(none)).toBe(false)
  })

  it("says what an answer did", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ said: "« Voiture 2 » choisi : l’exécution reprend." }), { status: 200, headers: { "content-type": "application/json" } })))
    const answered = vi.fn()
    render(<QuestionRow q={waiting(listQuestion())} answered={answered} />)
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Voir la demande" })) })
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Choisir le 2 : Voiture 2" })) })
    expect(answered).toHaveBeenCalledWith({ text: "« Voiture 2 » choisi : l’exécution reprend.", bad: false })
  })

  it("is read on the approval of its workflow, with both arms drawn", () => {
    expect(askSteps(parseDefinition(definition))?.asks).toEqual([{ step: "which", context: "'?'", options: [], from: "tri.cars" }])
    const step = definitionSteps(JSON.parse(definition)).get("which")!
    expect(portsOf({ id: "which", kind: "ask", label: "which" }, [], step).map((port) => port.label)).toEqual(["chosen", "on_refused"])
    expect([branchWords("ask", "chosen", step), branchWords("ask", "on_refused", step), branchWords("ask", "oui")]).toEqual(["un choisi", "aucun", "oui"])
  })

  it("opens the page of an item as other displays do", () => {
    read(listQuestion())
    const link = document.querySelector("[data-choose-item] a")!
    expect(link.getAttribute("href")).toBe("https://example.org/1")
    expect([link.getAttribute("target"), link.getAttribute("rel")]).toEqual(["_blank", "noopener noreferrer nofollow"])
    // Two offers of one site are told apart by the rest of the address.
    const said = [...document.querySelectorAll("[data-choose-item] a")].map((a) => a.textContent)
    expect(said[0]).toContain("https://example.org/1")
    expect(said[1]).toContain("example.org/2")
  })

  it("says in its own words, outside any quotation, where the list begins", () => {
    read(listQuestion())
    const heading = screen.getByText("Éléments à choisir, numérotés par Bosco")
    expect(heading.closest("figure")).toBeNull()
    const [context, list] = [...document.querySelectorAll("figure")]
    expect(context.compareDocumentPosition(heading) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(heading.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  })

  it("holds every item whole in the exact data, and says when fields are not shown", () => {
    const whole = items.map((item) => ({ ...item, seller: "Vendeur" }))
    const said = "Certains champs de ces éléments ne sont pas affichés ; ils sont dans « Les données exactes »."
    read({ ...listQuestion(), request: { context: "Laquelle ?", choose: { items: whole, shown: items, unshown: true } } })
    expect(screen.getByText(said).closest("figure")).toBeNull()
    expect(JSON.parse(document.querySelector("[data-ask-context-exact]")!.textContent!)).toEqual({ question: "Laquelle ?", éléments: whole })
    cleanup()
    read(listQuestion())
    expect(screen.queryByText(said)).toBeNull()
  })

  it("writes its values and titles without loss", () => {
    const question = listQuestion()
    const exact = [{ title: "2026-12-20T09:00:01+01:00", value: 1.2341, text: "2026-12-20T12:30:59+01:00" }, { title: "2026-12-20T09:00:02.5+01:00", value: 0.0000001234 }]
    question.display = { title: "", summary: "", blocks: [{ type: "list", numbered: true, exact: true, items: exact }] }
    read(question)
    const rows = [...document.querySelectorAll("[data-choose-item]")].map((row) => row.textContent)
    expect(rows[0]).toMatch(/:00:01/)
    expect(rows[0]).toMatch(/:30:59/)
    expect(rows[0]).toMatch(/1,2341/)
    expect(rows[1]).toMatch(/:00:02,5.*0,0000001234/)
  })
})
