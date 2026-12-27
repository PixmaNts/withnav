import type { SessionView } from "@withnav/chat"
import { describe, expect, it } from "vitest"
import { acpDraftsIn } from "./acp-drafts"
import { mcpDraftsIn } from "./mcp-drafts"
import { missionDraftsIn } from "./mission-drafts"
import { draftsIn } from "./persona-drafts"
import { settingsDraftsIn } from "./settings-drafts"

/** A draft of each kind, as its tool returns it. */
const KINDS: [string, (view: SessionView) => { call: string }[], object][] = [
  ["persona_draft", draftsIn, { kind: "edit", persona: "p", base_revision: "r", save: { method: "PUT", body: { revision: "r", role: "", tools: [] } } }],
  ["mcp_draft", mcpDraftsIn, { id: "s", url: "u", origin: "o", persona: "p", base_revision: "r", headers: {} }],
  ["acp_agent_draft", acpDraftsIn, { id: "a", name: "n", folder: "f", mode: "m", base_revision: "r", env: {}, command: [] }],
  ["settings_draft", settingsDraftsIn, { document: "backups", title: "t", base_revision: "r", changes: {}, lines: [] }],
  ["mission_draft", missionDraftsIn, { kind: "mission", status: "not_scheduled", mission: { persona: "p", goal: "g", in_minutes: 5 } }],
]

const view = (...calls: { id: string; name: string; status: string; output?: string }[]) => ({ tools: Object.fromEntries(calls.map((c) => [c.id, c])) }) as unknown as SessionView

describe.each(KINDS)("a %s", (name, read, draft) => {
  const output = JSON.stringify({ saved: false, draft })

  it("is read from each successful call of its tool, oldest first", () => {
    expect(read(view({ id: "1", name, status: "ok", output }, { id: "2", name, status: "ok", output })).map((d) => d.call)).toEqual(["1", "2"])
  })

  it.each([
    ["another tool", { name: "read", status: "ok", output }], ["a failed call", { name, status: "error", output }], ["no result", { name, status: "ok" }],
    ["text that is not JSON", { name, status: "ok", output: "{" }], ["a list", { name, status: "ok", output: "[]" }],
    ["a result that saved", { name, status: "ok", output: JSON.stringify({ saved: true, draft }) }],
    ["a result that says nothing of saving", { name, status: "ok", output: JSON.stringify({ draft }) }],
    ["no draft", { name, status: "ok", output: JSON.stringify({ saved: false, draft: [draft] }) }],
  ])("is not read from %s", (_, call) => {
    expect(read(view({ id: "1", ...call }))).toEqual([])
  })
})
