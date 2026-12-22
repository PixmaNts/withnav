/// <reference types="node" />
import { readFileSync } from "node:fs"
import { describe, expect, it } from "vitest"

// The layout keeps one scroll container, the main panel; this keeps its three rules in the source.
const css = readFileSync(`${process.cwd()}/src/styles/index.css`, "utf8")
const app = readFileSync(`${process.cwd()}/src/engine/app.tsx`, "utf8")
const shell = readFileSync(`${process.cwd()}/src/engine/shell.css`, "utf8")

describe("one scroll container", () => {
  it("never lets the page itself scroll", () => {
    expect(css).toContain("html, body { height: 100%; overflow: hidden; }")
  })
  it("positions the shell and the main panel, so absolute descendants (.sr-only labels) scroll and clip inside main", () => {
    expect(shell).toMatch(/\.wn-shell \{[^}]*position: relative;[^}]*overflow: hidden;/)
    expect(app).toMatch(/<main [^>]*className="@container relative flex min-h-0 min-w-0 flex-col overflow-auto/)
  })
})
