import type { Step } from "./definition"
import type { ObjectValue } from "./workflow-graph"
import { objectValue } from "../json"

/**
 * One `tool` step that keeps its tool's answer as text: an MCP tool, or a native tool that only reads
 * (`server` is absent). `truncates` says whether a longer text is cut or fails the step.
 */
export type TextCall = { step: string; server?: string; name: string; arguments: [string, string][]; maxBytes: number; truncates: boolean }

/** A `tool` step as the text it reads, or null for any other. */
export function textCall(step: Step | undefined): TextCall | null {
  const tool = step?.tool
  if (!tool?.text) return null
  return { step: step!.id, ...(tool.native ? {} : { server: tool.server }), name: tool.native ?? tool.name!,
    arguments: Object.entries(tool.arguments), maxBytes: tool.text.max_bytes, truncates: tool.text.too_long === "truncate" }
}

/** Whether `step` calls one of the host's native tools rather than an MCP server's. */
export const callsNative = (step: ObjectValue | undefined) => typeof objectValue(step?.tool)?.native === "string"

const NATIVE_RIGHT = /^native:(.+)$/

/** The right a text call asks for, as the proposal's `rights_delta` writes it. */
export const textRight = (call: Pick<TextCall, "server" | "name">) => call.server === undefined ? `native:${call.name}` : `mcp:${call.server}/${call.name}`

/** A withdrawable tool right in words: an app’s action by name, `<server>/<tool>` as it is, `native:<tool>` as the native tool it names. */
export const toolWords = (target: string) => {
  const app = /^(?:mcp:)?app:([a-z0-9_-]+)\/(.+)$/.exec(target)
  if (app) return `l’action ${app[2]} de l’app ${app[1]}`
  const native = NATIVE_RIGHT.exec(target)
  return native ? `l’outil natif ${native[1]}` : target
}
