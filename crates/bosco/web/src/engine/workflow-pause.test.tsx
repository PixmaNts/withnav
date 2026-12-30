// @vitest-environment jsdom
import { act, cleanup, fireEvent, render } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { WorkflowPause } from "./workflow-pause"

const ID = "relance web"
const PATH = `/api/v1/workflows/${encodeURIComponent(ID)}`
const running = { paused: false, sentences: ["Aucune exécution n’est en cours.", "Une note envoyée pendant la pause sera refusée."], catch_up: [] }
const paused = { paused: true, sentences: ["2 exécution(s) en attente repartiront à la reprise."], catch_up: ["2026-12-09T09:20:00Z"] }
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

async function mount(...answers: (() => Response)[]) {
  const calls: string[] = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push(`${init?.method ?? "GET"} ${String(input)}`)
    return answers[calls.length - 1]()
  }))
  render(<WorkflowPause id={ID} />)
  await settle()
  return calls
}
const settle = () => act(async () => { for (let i = 0; i < 6; i++) await Promise.resolve() })
const panel = () => document.querySelector<HTMLElement>('[data-section="workflow-pause"]')!
const press = async (action: string) => { fireEvent.click(panel().querySelector(`[data-action="${action}"]`)!); await settle() }

describe("the owner's pause of a workflow", () => {
  it("says what pausing does, then one press pauses it and shows what waits for the resume", async () => {
    const calls = await mount(() => json(running), () => json(paused), () => json(running))
    expect(panel().textContent).toContain("Une note envoyée pendant la pause sera refusée.")
    await press("pause")
    expect(panel().textContent).toContain("Workflow en pause")
    expect(panel().textContent).toContain("2 exécution(s) en attente repartiront à la reprise.")
    expect(panel().querySelector("[data-pause-catch-up]")).toBeTruthy()
    await press("resume")
    expect(panel().textContent).not.toContain("Workflow en pause")
    expect(calls).toEqual([`GET ${PATH}/pause`, `POST ${PATH}/pause`, `POST ${PATH}/resume`])
  })

  it("says the code of a refused pause", async () => {
    await mount(() => json(running), () => new Response(JSON.stringify({ code: "not_in_service" }), { status: 409, headers: { "content-type": "application/problem+json" } }))
    await press("pause")
    expect(panel().querySelector("[data-pause-notice]")!.textContent).toBe("Réponse non reçue, appuyez à nouveau : not_in_service.")
  })

  it("keeps the button after a lost answer, so that it can be pressed again", async () => {
    const calls = await mount(() => json(running), () => { throw new TypeError("network") }, () => json(paused))
    await press("pause")
    expect(panel().querySelector("[data-pause-notice]")!.textContent).toContain("c’est peut-être déjà fait")
    await press("pause")
    expect(panel().textContent).toContain("Workflow en pause")
    expect(calls).toHaveLength(3)
  })
})
