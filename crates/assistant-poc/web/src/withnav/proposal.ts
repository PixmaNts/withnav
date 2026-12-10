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
export const PROPOSAL_STATUSES = ["pending", "approved", "refused", "superseded", "invalid"] as const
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
  /** The earlier proposal this one replaces, when the server says so (an integer id); null when absent or unreadable. */
  replaces: number | null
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
    replaces: typeof v.replaces === "number" && Number.isSafeInteger(v.replaces) && v.replaces >= 0 && v.replaces !== id ? v.replaces : null,
  }
}

/**
 * Statuses of a proposal that really took the server's pending slot, so its `replaces` is authoritative. An invalid
 * proposal, or one whose status this page doesn't know, replaces nothing here, whatever field it carries.
 */
const REPLACING = new Set<ProposalStatus>(["pending", "approved", "refused", "superseded"])

/**
 * The tool calls whose proposal a later one replaced, from the conversation in display order (the event order). Each
 * `replaces: N` collapses the nearest earlier proposal N, not any card with that number: the prototype's numbers restart
 * with the server, so an older card may share it. Recomputed from the whole view, so a replayed or repeated event
 * neither revives nor double-counts anything.
 */
export function replacedCalls(ordered: ToolCall[]): Set<string> {
  const out = new Set<string>()
  const seen: { call: string; id: number }[] = []
  for (const call of ordered) {
    const p = proposalOf(call)
    if (!p) continue
    if (p.replaces !== null && REPLACING.has(p.status)) {
      for (let i = seen.length - 1; i >= 0; i--) if (seen[i].id === p.replaces) { out.add(seen[i].call); break }
    }
    seen.push({ call: call.id, id: p.rawId })
  }
  return out
}

/** Approve only a pending proposal shown in full: a readable workflow and no error. */
export const approvable = (p: ToolProposal) => p.status === "pending" && p.workflow !== null && p.errors.length === 0

/** The prototype's existing same-origin decision routes; a 2xx answers with the state, so the decision is recorded. */
export async function decideProposal(p: ToolProposal, approve: boolean): Promise<Result<null>> {
  const r = await post(approve ? "/api/approve" : "/api/refuse", { proposal_id: p.rawId })
  return r.ok ? { ok: true, value: null } : r
}
