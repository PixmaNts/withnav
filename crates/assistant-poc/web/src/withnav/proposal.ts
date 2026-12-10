import { post, type Result, type Workflow } from "../api"
import type { ToolCall } from "./reducer"

/**
 * The prototype's MCP proposal tool, as fixed by the pilot on 2026-12-10: named `propose_workflow`, its result in the
 * tool end event (`tool.post_call.output`) is JSON {proposal_id, explanation, workflow, errors, status}. Only that tool
 * becomes a proposal card; any other tool is an ordinary tool row, whatever its output looks like.
 */
export const PROPOSE_TOOL = "propose_workflow"
export const PROPOSAL_STATUSES = ["pending", "approved", "refused", "superseded"] as const
/** "unknown": a status this page doesn't know; nothing can be done on it from here. */
export type ProposalStatus = (typeof PROPOSAL_STATUSES)[number] | "unknown"

export type ToolProposal = {
  proposalId: string
  /** The id exactly as the tool returned it, sent back as is to /api/approve and /api/refuse. */
  rawId: number | string
  explanation: string
  workflow: Workflow | null
  errors: string[]
  /** The status when the tool answered. A later decision is not in the replay; the server is asked when acting. */
  status: ProposalStatus
}

const isObj = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)

/** The proposal of a finished propose_workflow call, or null for any other call or an unreadable result. */
export function proposalOf(call: ToolCall): ToolProposal | null {
  if (call.name !== PROPOSE_TOOL || call.status !== "ok" || !call.output) return null
  let v: unknown
  try { v = JSON.parse(call.output) } catch { return null }
  if (!isObj(v)) return null
  const id = v.proposal_id
  if (!(typeof id === "number" && Number.isFinite(id)) && !(typeof id === "string" && id)) return null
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
