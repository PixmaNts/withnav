import { ask } from "../api"

// The rights granted beyond the personas' definitions (`crates/bosco-api/src/web.rs`): read, and taken back one at
// a time. There is deliberately no call here that grants or restores one.

export type RuleGrant = {
  id: number
  /** The tool's name, or `external_directory` or `doom_loop`. */
  action: string
  pattern: string
  scope: "everyone" | "folder" | "agent" | "persona_folder" | string
  folder?: string
  personas: string[]
  origin: "always" | "manual" | "flow" | string
  created_at: string
  last_used_at?: string
  /** Active workflows whose tool step this rule may let run. */
  affects: string[]
  /** Other listed rules that also match this rule's action. */
  covered_by?: number[]
}

export type WorkflowRight = {
  workflow: string
  persona?: string
  state: string
  version: number
  kind: "tool" | "execute"
  /** `<server>/<tool>` or `native:<tool>` for a tool, the allowed persona for execute. */
  target: string
  approved_at?: number
  steps?: string[]
  pinned: boolean
  unfinished_runs: number
  withdrawn_at?: number
  /** For execute, the persona's other active workflows that call this one. */
  callers?: { workflow: string; call_steps: string[]; agent_steps: string[] }[]
}

/** The tools one agent step was approved with: listed, never withdrawn here. */
export type AgentStepTools = {
  workflow: string
  persona?: string
  state: string
  version: number
  active: boolean
  approved_at?: number
  step: string
  tools: string[]
}

/** A button of an app that sends without asking. */
export type Waiver = { id: number; app_id: string; title: string; button: string; target: string; granted_at: number }

export type Rights = { rules_available: boolean; rules: RuleGrant[]; workflows: WorkflowRight[]; agent_tools: AgentStepTools[]; apps: Waiver[] }

const BASE = "/api/v1/admin/rights"

export const getRights = () => ask<Rights>("GET", BASE)

export const withdrawRule = (id: number) => ask<void>("DELETE", `${BASE}/rules/${id}`)

export const withdrawWaiver = (id: number) => ask<void>("DELETE", `${BASE}/apps/${id}`)

export const withdrawWorkflowRight = (right: WorkflowRight) =>
  ask<void>("POST", `${BASE}/workflows/${encodeURIComponent(right.workflow)}/withdraw`, { kind: right.kind, target: right.target })
