import { describe, expect, it } from "vitest"
import cases from "../../../../assistant-core/src/display/values.json"
import { number, origin, toolName, visible, words } from "./values"

/** The cases `assistant-core` writes Telegram's text from: a figure must read the same in both places. */
describe("a value of a display", () => {
  it.each(cases.numbers as [number, string | null, string][])("writes %s %s as %s", (value, unit, wanted) => {
    expect(number(value, unit ?? undefined)).toBe(wanted)
  })
  it.each(cases.texts as [string, string][])("reads %s as %s", (text, wanted) => {
    expect(words(text)).toBe(wanted)
  })
  it.each(cases.tools as [string, string][])("names %s %s", (tool, wanted) => {
    expect(toolName(tool)).toBe(wanted)
  })
  it.each(cases.origins as [string | null, boolean, boolean, string][])("says who gave what %s holds (names %s, units %s)", (tool, named, unit, wanted) => {
    expect(origin(tool, named, unit)).toBe(wanted)
  })
  it.each(["\u200b", "\u200e", "\u200f", "\u202a", "\u202e", "\u2066", "\u2069", "\ufeff"])("writes out the hidden character %j", (c) => {
    expect(visible(`a${c}b`)).toBe(`a⟨U+${c.charCodeAt(0).toString(16).toUpperCase().padStart(4, "0")}⟩b`)
    expect(visible("é 🎄\n")).toBe("é 🎄\n")
  })
})
