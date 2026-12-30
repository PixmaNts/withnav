// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { getRun, type RunItem } from "./api"
import { ErasedNotice, ErasedPill } from "./runs"

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const run: RunItem = { id: "r", workflow_id: "w", state: "succeeded" }

describe("an erased run", () => {
  it("says its detail was erased, and a run with its detail says nothing", () => {
    const { container, rerender } = render(<><ErasedPill run={run} /><ErasedNotice run={run} /></>)
    expect(container.textContent).toBe("")
    const erased = { ...run, detail_erased_at: "2026-12-21T09:00:00Z" }
    rerender(<><ErasedPill run={erased} /><ErasedNotice run={erased} /></>)
    expect(container.textContent).toContain("détail effacé")
    expect(container.textContent).toMatch(/Détail effacé le .*2026|Détail effacé le .*déc/)
    expect(container.textContent).toContain("effacés définitivement")
  })

  it("keeps the mark the service sends", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ ...run, detail_erased_at: "2026-12-21T09:00:00Z", path: [], outputs: [], effects: [] }), { status: 200 })))
    expect((await getRun("r"))?.detail_erased_at).toBe("2026-12-21T09:00:00Z")
  })
})
