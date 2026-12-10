import type { Workflow } from "../api"
import type { ToolCall } from "./reducer"

/**
 * A workflow proposal carried by a tool result. The propose tool's name, where its result sits (output or metadata)
 * and how a decision on it reaches the prototype's /api/approve and /api/refuse are not fixed yet (asked 2026-12-10).
 * Until they are, a successful tool result whose output parses to the POST /api/propose answer
 * ({explanation, workflow, errors, proposal_id}) is shown as a read-only card: matched on that shape alone, never on
 * a guessed tool name, and never approvable from the chat.
 */
export type ToolProposal = { proposalId: string; explanation: string; workflow: Workflow | null; errors: string[] }

const isObj = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)

export function proposalOf(call: ToolCall): ToolProposal | null {
  if (call.status !== "ok" || !call.output) return null
  let v: unknown
  try { v = JSON.parse(call.output) } catch { return null }
  if (!isObj(v) || !("workflow" in v) || !("proposal_id" in v)) return null
  const id = v.proposal_id
  if (!(typeof id === "number" && Number.isFinite(id)) && !(typeof id === "string" && id)) return null
  return {
    proposalId: String(id),
    explanation: typeof v.explanation === "string" ? v.explanation : "",
    workflow: isObj(v.workflow) && Array.isArray(v.workflow.steps) ? (v.workflow as unknown as Workflow) : null,
    errors: Array.isArray(v.errors) ? v.errors.map((e) => (typeof e === "string" ? e : JSON.stringify(e))) : [],
  }
}
