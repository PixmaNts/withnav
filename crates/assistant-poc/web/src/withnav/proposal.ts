import { post, type Result, type Workflow } from "../api"
import type { ToolCall } from "./reducer"
import { isProposalTool } from "./toolLabel"

/**
 * The prototype's proposal tool, as fixed by the pilot on 2026-12-10 (a correction of the name given earlier that day):
 * named `workflow_propose`, its result in the tool end event (`tool.post_call.output`) is JSON {proposal_id (integer),
 * explanation, workflow (object or null), errors (array), status ("pending")}. Only that tool becomes a proposal card;
 * any other tool is an ordinary tool row, whatever its output looks like. It reaches WithNav as `mcp__poc__workflow_propose`;
 * the bare name is accepted too, but not the same tool name from another MCP server (see isProposalTool).
 */
export const PROPOSE_TOOL = "workflow_propose"
export const PROPOSAL_STATUSES = ["pending", "approved", "refused", "superseded"] as const
/** "unknown": a status this page doesn't know; nothing can be done on it from here. */
export type ProposalStatus = (typeof PROPOSAL_STATUSES)[number] | "unknown"

export type ToolProposal = {
  proposalId: string
  /** The integer id the tool returned, sent back as is to /api/approve and /api/refuse. */
  rawId: number
  explanation: string
  workflow: Workflow | null
  errors: string[]
  /** The status when the tool answered. A later decision is not in the replay; the server is asked when acting. */
  status: ProposalStatus
}

const isObj = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)

/** The proposal of a finished workflow_propose call, or null for any other call or an unreadable result. */
export function proposalOf(call: ToolCall): ToolProposal | null {
  if (!isProposalTool(call.name) || call.status !== "ok" || !call.output) return null
  let v: unknown
  try { v = JSON.parse(call.output) } catch { return null }
  if (!isObj(v)) return null
  const id = v.proposal_id
  // An integer, as the contract says; anything else is not taken for an id, so the card is never bound to a guess.
  if (typeof id !== "number" || !Number.isSafeInteger(id) || id < 0) return null
  return {
    proposalId: String(id),
    rawId: id,
    explanation: typeof v.explanation === "string" ? v.explanation : "",
    workflow: isObj(v.workflow) && Array.isArray(v.workflow.steps) ? (v.workflow as unknown as Workflow) : null,
    errors: Array.isArray(v.errors) ? v.errors.map((e) => (typeof e === "string" ? e : JSON.stringify(e))) : [],
    status: (PROPOSAL_STATUSES as readonly unknown[]).includes(v.status) ? (v.status as ProposalStatus) : "unknown",
  }
}

/** Approve only a pending proposal shown in full: a readable workflow and no error. */
export const approvable = (p: ToolProposal) => p.status === "pending" && p.workflow !== null && p.errors.length === 0

/** The prototype's existing same-origin decision routes; a 2xx answers with the state, so the decision is recorded. */
export async function decideProposal(p: ToolProposal, approve: boolean): Promise<Result<null>> {
  const r = await post(approve ? "/api/approve" : "/api/refuse", { proposal_id: p.rawId })
  return r.ok ? { ok: true, value: null } : r
}
