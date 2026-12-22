import { describe, expect, it } from "vitest"
import type { RunDetail } from "./api"
import { nodeRunStatus } from "./workflow-canvas"

const run = (right_withdrawn?: string) => ({
  id: "r", workflow_id: "w", definition_version: 1, state: "failed", failure_cause: "revoked",
  path: [], truncated: false, outputs: [], effects: [], right_withdrawn,
}) as unknown as RunDetail

const trace = { reached: new Set<string>(), stopped: "search" } as never
const node = { id: "search", kind: "tool", label: "search" }

describe("a run refused for a withdrawn right", () => {
  it("says the right was withdrawn at that step", () => {
    expect(nodeRunStatus(node, trace, run("search"))).toBe("Refusé : vous avez retiré le droit de cet appel")
  })

  it("keeps its words for any other refusal", () => {
    expect(nodeRunStatus(node, trace, run())).not.toMatch(/retiré le droit/)
  })
})
