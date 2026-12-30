import { readFileSync } from "node:fs"
import { describe, expect, it } from "vitest"

/**
 * The Conversation tab renders nav's stylesheet in a shadow root: every token it reads must be defined on that root's
 * host (conversation.css), or the rule falls back to nothing and the chat loses its colours or fonts.
 */
const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8")
const navStyles = read("../../../../../webui/src/styles.css")
const bridge = read("./conversation.css")
const themes = read("../styles/themes.css")
const crew = read("../../../../../webui/src/components/Crew.tsx")

const declared = (css: string) => new Set([...css.matchAll(/(--[\w-]+)\s*:/g)].map((m) => m[1]))
const hostBlock = bridge.match(/:host\s*\{([^}]*)\}/)?.[1] ?? ""
const onHost = declared(hostBlock)
/** Tokens the page's own Moss theme sets on <html>, which a shadow root inherits. */
const fromPage = declared(themes.match(/\[data-theme="moss-light"\]\{([^}]*)\}/)?.[1] ?? "")

describe("the Conversation tab's token bridge", () => {
  it("defines on the shadow host every token nav's stylesheet reads without a fallback", () => {
    const used = new Set([...navStyles.matchAll(/var\((--[\w-]+)\)/g)].map((m) => m[1]))
    // Set inline on each crew badge by Crew.tsx, never by a theme.
    used.delete("--crew-color")
    expect(used.size).toBeGreaterThan(15)
    expect([...used].filter((name) => !onHost.has(name))).toEqual([])
  })

  it("writes the thread's notices in the page's text font, not nav's monospace", () => {
    expect(bridge).toMatch(/\.notice\s*\{[^}]*font-family:\s*var\(--font-ui\)/)
  })

  it("finds each crew colour on the host or in the page's Moss theme", () => {
    const colours = [...(crew.match(/const colors[^{]*\{([^}]*)\}/)?.[1] ?? "").matchAll(/:\s*"(\w+)"/g)].map((m) => `--${m[1]}`)
    expect(colours.length).toBeGreaterThan(3)
    expect(colours.filter((name) => !onHost.has(name) && !fromPage.has(name))).toEqual([])
  })

  it("finds every token in each of the eight palettes the picker offers, so the chat follows any of them", () => {
    for (const family of ["moss", "tide", "ayu", "nord"]) for (const mode of ["light", "dark"]) {
      const block = declared(themes.match(new RegExp(`\\[data-theme="${family}-${mode}"\\]\\{([^}]*)\\}`))?.[1] ?? "")
      expect([...fromPage].filter((name) => !block.has(name)), `${family}-${mode}`).toEqual([])
    }
  })
})
