// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import type { RunQuestion } from "./api"
import { EngineWorkflows } from "./workflows"

// A clock workflow whose one instant passes while its detail is open. The engine app re-reads
// tasks and proposals every 30 s and re-renders this screen with a new `proposals` array each time; the
// detail must still re-read the workflow on its own 30 s pace and show the start without a reload
// (observed 2026-12-12 on an isolated host: the page stayed « scheduled » past 70 s while the run
// had succeeded at its instant).
const AT = "2026-12-12T21:30:39+01:00"
const RUN = "clock:once:first-clock:1"
const base = {
  id: "first-clock", state: "enabled", mode: "parallel", persona: "coordinator", active_version: 1,
  subscriptions: [{ kind: "clock.once", version: 1 }], sentence: `Une fois, à ${AT} : écrit hour = dates.hour(now).`, failure_streak: 0,
  definition_hash: "a".repeat(64), outputs: [{ name: "hour", type: "integer" }],
  graph: { nodes: [{ id: "event", kind: "trigger", label: `clock.once@1 : une fois, à ${AT}` }, { id: "wake", kind: "output", label: "hour = dates.hour(now)" }], edges: [{ from: "event", to: "wake" }] },
}
const run = { id: RUN, workflow_id: "first-clock", definition_version: 1, state: "succeeded", event_kind: "clock.once@1", occurred_at: AT }

let started = false
const reads: string[] = []
const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } })
function host(input: RequestInfo | URL) {
  const path = String(input)
  reads.push(path)
  const clock = started ? { at: AT, state: "started", run_id: RUN, run_state: "succeeded" } : { at: AT, state: "scheduled" }
  if (path.startsWith("/api/v1/workflows?")) return json({ items: [{ ...base, clock }], watermark: 0 })
  if (path === "/api/v1/workflows/first-clock") return json({ ...base, clock })
  if (path === "/api/v1/workflows/first-clock/definition") return json({ definition: { id: "first-clock", persona: "coordinator", inputs: [], steps: [{ id: "wake", output: { hour: "dates.hour(now)" } }] }, persona: "coordinator", version: 1 })
  if (path.startsWith("/api/v1/runs?workflow=first-clock")) return json({ items: started ? [run] : [], watermark: 0 })
  return new Response(null, { status: 404 })
}

beforeEach(() => {
  vi.useFakeTimers()
  started = false
  reads.length = 0
  window.location.hash = "#workflows/first-clock"
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => host(input)))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.useRealTimers() })

// The app hands its screens one stable sign-out callback.
const signedOut = () => {}
const flush = () => act(async () => { await vi.advanceTimersByTimeAsync(0) })
const state = () => document.querySelector(".wf-head [data-clock-state]")?.getAttribute("data-clock-state")

describe("an open clock workflow while the app keeps re-rendering it", () => {
  it("shows its start within one re-read even when the parent re-renders more often than 30 s", async () => {
    const view = render(<EngineWorkflows onSignedOut={signedOut} proposals={[]} />)
    await flush()
    expect(state()).toBe("scheduled")
    started = true
    // The parent re-renders every 10 s with a fresh proposals array, as the app's own poll does.
    for (let s = 0; s < 40; s += 10) {
      await act(async () => { await vi.advanceTimersByTimeAsync(10_000) })
      view.rerender(<EngineWorkflows onSignedOut={signedOut} proposals={[]} />)
      await flush()
    }
    expect(state()).toBe("started")
    expect(document.querySelector('.wf-head [data-action="clock-run"]')?.getAttribute("data-run-id")).toBe(RUN)
  })

  it("stops re-reading once its one run has ended", async () => {
    started = true
    render(<EngineWorkflows onSignedOut={signedOut} proposals={[]} />)
    await flush()
    expect(state()).toBe("started")
    const before = reads.length
    await act(async () => { await vi.advanceTimersByTimeAsync(95_000) })
    expect(reads.length).toBe(before)
  })
})
