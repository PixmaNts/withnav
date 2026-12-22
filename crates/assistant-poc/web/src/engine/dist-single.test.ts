import { readFileSync } from "node:fs"
import { expect, it } from "vitest"

/**
 * The committed page the assistant embeds (dist-single/index.html) carries nav's chat but none of nav's credential
 * handling: no token key, no browser storage, no bearer, no nav session route.
 */
it("embeds no trace of nav's credential or routes", () => {
  const page = readFileSync(new URL("../../dist-single/index.html", import.meta.url), "utf8")
  expect(page.length).toBeGreaterThan(100_000)
  expect(page).toContain("data-chat-host")
  // The MCP servers screen explains how to write an Authorization reference; those words send nothing.
  const HELP = ["Authorization=Bearer {secret:mon_jeton}", "éventuellement précédée de Bearer, Basic ou Token"]
  const code = HELP.reduce((text, help) => text.replaceAll(help, ""), page)
  for (const word of ["withnav.token", "navai.token", "sessionStorage", "Bearer", "/v1/sessions"]) expect(code.includes(word), word).toBe(false)
})
