// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { RunNow } from "./run-now"

const reply = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": status < 400 ? "application/json" : "application/problem+json" } })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("Lancer maintenant", () => {
  it("starts the workflow once, however often it is pressed while it answers", async () => {
    const sent: string[] = []
    let answer: (response: Response) => void = () => {}
    vi.stubGlobal("fetch", (path: string) => { sent.push(path); return new Promise<Response>((resolve) => { answer = resolve }) })
    const started: string[] = []
    render(<RunNow id="veille" onStarted={(run) => started.push(run)} />)
    const button = screen.getByRole("button", { name: "Lancer maintenant" })
    fireEvent.click(button)
    fireEvent.click(button)
    await act(async () => { answer(reply(200, { run_id: "event:1:veille", already: false })) })
    expect(sent).toEqual(["/api/v1/workflows/veille/run"])
    expect(started).toEqual(["event:1:veille"])
    expect(screen.getByRole("status").textContent).toBe("Lancé.")
  })

  it("says a start whose reply is lost may already be done", async () => {
    vi.stubGlobal("fetch", async () => { throw new TypeError("network") })
    render(<RunNow id="veille" onStarted={() => {}} />)
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Lancer maintenant" })) })
    expect(screen.getByRole("status").textContent).toContain("c’est peut-être déjà fait")
  })

  it("says why it did not start", async () => {
    vi.stubGlobal("fetch", async () => reply(409, { code: "runs_per_day_reached" }))
    render(<RunNow id="veille" onStarted={() => {}} />)
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Lancer maintenant" })) })
    expect(screen.getByRole("status").textContent).toBe("Son plafond d’exécutions par jour est atteint.")
  })
})
