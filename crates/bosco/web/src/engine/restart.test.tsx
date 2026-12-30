// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react"
import { RestartNote } from "./restart"

type State = { instance: string; available: boolean; why?: string; detail?: string; waiting: boolean; turns: { persona: string; name: string | null; state: string }[] }
const state = (over: Partial<State> = {}): State => ({ instance: "one", available: true, waiting: false, turns: [], ...over })
const calls: string[] = []

function host(answer: () => State) {
  calls.length = 0
  vi.stubGlobal("fetch", async (_path: string, init?: RequestInit) => {
    calls.push(`${init?.method ?? "GET"} ${init?.body ?? ""}`.trim())
    return new Response(JSON.stringify(answer()), { status: 200, headers: { "content-type": "application/json" } })
  })
}
const press = async (name: string) => act(async () => { fireEvent.click(screen.getByRole("button", { name })) })
const wait = async () => act(async () => { await vi.advanceTimersByTimeAsync(1100) })

describe("the restart button", () => {
  afterEach(() => { cleanup(); vi.useRealTimers(); vi.unstubAllGlobals() })

  it("restarts at once when nothing is under way, then reloads the page on the new process", async () => {
    vi.useFakeTimers()
    let instance = "one"
    host(() => state({ instance }))
    const reload = vi.fn()
    render(<RestartNote reload={reload} />)
    await press("Redémarrer Bosco")
    expect(calls).toEqual(["GET", 'POST {"when":"now"}'])
    await wait()
    expect(reload).not.toHaveBeenCalled()
    instance = "two"
    await wait()
    expect(reload).toHaveBeenCalledTimes(1)
  })

  it("names the turns under way and offers to wait or to restart anyway", async () => {
    host(() => state({ turns: [{ persona: "budget", name: "Comptable", state: "working" }] }))
    render(<RestartNote />)
    await press("Redémarrer Bosco")
    expect(document.body.textContent).toContain("Comptable travaille.")
    expect(calls).toEqual(["GET"])
    await press("Attendre la fin")
    expect(calls.at(-1)).toBe('POST {"when":"idle"}')
  })

  it("says a restart whose reply is lost may be under way", async () => {
    vi.stubGlobal("fetch", async (_: string, init?: RequestInit) => {
      if (init?.method === "POST") throw new TypeError("network")
      return new Response(JSON.stringify(state()))
    })
    render(<RestartNote />)
    await press("Redémarrer Bosco")
    expect(screen.getByRole("alert").textContent).toContain("c’est peut-être déjà fait")
  })

  it("says a refused restart was not answered for", async () => {
    vi.stubGlobal("fetch", async (_: string, init?: RequestInit) => init?.method === "POST"
      ? new Response(JSON.stringify({ code: "forbidden" }), { status: 403, headers: { "content-type": "application/problem+json" } })
      : new Response(JSON.stringify(state())))
    render(<RestartNote />)
    await press("Redémarrer Bosco")
    expect(screen.getByRole("alert").textContent).toBe("Bosco n’a pas répondu. Vérifiez qu’il tourne, puis recommencez.")
  })

  it("says in words why this Bosco cannot restart itself, and asks for nothing", async () => {
    host(() => state({ available: false, why: "platform" }))
    render(<RestartNote />)
    await press("Redémarrer Bosco")
    expect(document.body.textContent).toContain("Sur ce système, Bosco ne peut pas se relancer lui-même. Arrêtez-le, puis relancez-le.")
    expect(calls).toEqual(["GET"])
  })
})
