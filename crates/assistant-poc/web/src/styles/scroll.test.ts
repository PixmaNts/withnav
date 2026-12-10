/// <reference types="node" />
import { readFileSync } from "node:fs"
import { describe, expect, it } from "vitest"

// The rendered layout is checked in a real browser by scripts/scroll-check.mjs; this keeps its three rules in the source.
const css = readFileSync(`${process.cwd()}/src/styles/index.css`, "utf8")
const app = readFileSync(`${process.cwd()}/src/app.tsx`, "utf8")

describe("one scroll container", () => {
  it("never lets the page itself scroll", () => {
    expect(css).toContain("html, body { height: 100%; overflow: hidden; }")
  })
  it("positions the shell and the main panel, so absolute descendants (.sr-only labels) scroll and clip inside main", () => {
    expect(app).toMatch(/<div className="relative flex h-dvh overflow-hidden/)
    expect(app).toMatch(/<main [^>]*className="@container relative flex min-h-0 flex-1 flex-col overflow-auto/)
  })
})
