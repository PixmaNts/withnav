/// <reference types="node" />
import { readFileSync } from "node:fs"
import { describe, expect, it } from "vitest"

// The page must be opaque from the canvas up; the rendered colours are checked in the browser screenshots, this keeps
// the rules from being dropped.
const css = readFileSync(`${process.cwd()}/src/styles/index.css`, "utf8")
const app = readFileSync(`${process.cwd()}/src/app.tsx`, "utf8")
const themes = readFileSync(`${process.cwd()}/src/styles/themes.css`, "utf8")

describe("opaque backgrounds", () => {
  it("gives html, body and the root the theme background", () => {
    expect(css).toMatch(/html, body, #root \{ background-color: var\(--background\); \}/)
  })
  it("gives the app shell and the scrolling main panel the theme background", () => {
    expect(app).toMatch(/className="flex h-dvh overflow-hidden bg-background/)
    expect(app).toMatch(/<main[^>]*className="[^"]*overflow-auto bg-background/)
  })
  it("uses opaque theme colours for every Moss background", () => {
    for (const theme of ["moss-light", "moss-dark"]) {
      const block = new RegExp(`\\[data-theme="${theme}"\\]\\{[^}]*--wn-bg:(#[0-9a-f]{6});`).exec(themes)
      expect(block?.[1]).toMatch(/^#[0-9a-f]{6}$/) // six hex digits: no alpha channel
    }
  })
})
