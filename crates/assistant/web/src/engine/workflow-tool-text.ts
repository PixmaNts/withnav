import { definitionSteps, objectValue, type ObjectValue } from "./workflow-graph"

/**
 * One `tool` step that keeps its tool's answer as text: an MCP tool, or a native tool that only reads
 * (`server` is absent). `truncates` says whether a longer text is cut or fails the step.
 */
export type TextCall = { step: string; server?: string; name: string; arguments: [string, string][]; maxBytes: number; truncates: boolean }

/** The native tools a step may call: `STEP_NATIVE_TOOLS` of the engine's validator. */
const NATIVE_TOOLS = new Set(["read", "grep", "glob", "fetch"])
const MAX_TEXT_BYTES = 32_000

/** A `tool` step as the text it reads, or null when it is not one in the shape the engine validates. */
export function textCall(step: ObjectValue | undefined): TextCall | null {
  const tool = objectValue(step?.tool)
  const text = objectValue(tool?.text)
  const args = objectValue(tool?.arguments)
  if (!step || typeof step.id !== "string" || !tool || !text || !args || "result" in tool) return null
  if (Object.values(args).some((value) => typeof value !== "string")) return null
  const native = "native" in tool
  const name = native ? tool.native : tool.name
  if (typeof name !== "string" || !name || (native ? "server" in tool || "name" in tool || !NATIVE_TOOLS.has(name) : typeof tool.server !== "string" || !tool.server)) return null
  const max = text.max_bytes
  if (typeof max !== "number" || !Number.isSafeInteger(max) || max < 1 || max > MAX_TEXT_BYTES) return null
  if (text.too_long !== "refuse" && text.too_long !== "truncate") return null
  return { step: step.id, ...(native ? {} : { server: tool.server as string }), name,
    arguments: Object.entries(args) as [string, string][], maxBytes: max, truncates: text.too_long === "truncate" }
}

/** The text calls of a definition's steps, at any depth. */
export function textCalls(definition: string): TextCall[] {
  let parsed: unknown
  try { parsed = JSON.parse(definition) } catch { return [] }
  return [...definitionSteps(objectValue(parsed)).values()].map(textCall).filter((call) => call !== null)
}

/** Whether `step` calls one of the host's native tools rather than an MCP server's. */
export const callsNative = (step: ObjectValue | undefined) => typeof objectValue(step?.tool)?.native === "string"

const NATIVE_RIGHT = /^native:(.+)$/

/** The right a text call asks for, as the card's `rights_delta` writes it. */
export const textRight = (call: Pick<TextCall, "server" | "name">) => call.server === undefined ? `native:${call.name}` : `mcp:${call.server}/${call.name}`

/** Whether `right` is the right to call a native tool a step may name. */
export const isNativeRight = (right: string) => NATIVE_TOOLS.has(NATIVE_RIGHT.exec(right)?.[1] ?? "")

/** A withdrawable tool right in words: an extension’s action by name, `<server>/<tool>` as it is, `native:<tool>` as the native tool it names. */
export const toolWords = (target: string) => {
  const extension = /^(?:mcp:)?extension:([a-z0-9_-]+)\/(.+)$/.exec(target)
  if (extension) return `l’action ${extension[2]} de l’extension ${extension[1]}`
  const native = NATIVE_RIGHT.exec(target)
  return native ? `l’outil natif ${native[1]}` : target
}
