import { EngineError } from "../api"

// The rights granted beyond the personas' definitions (`crates/assistant-api/src/web.rs`): read, and taken back one at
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

/** A button of an extension that sends without asking. */
export type Waiver = { id: number; extension_id: string; title: string; button: string; target: string; granted_at: number }

export type Rights = { rules_available: boolean; rules: RuleGrant[]; workflows: WorkflowRight[]; agent_tools: AgentStepTools[]; extensions: Waiver[] }

const BASE = "/api/v1/admin/rights"

async function call(path: string, init: RequestInit): Promise<unknown> {
  let response: Response
  try {
    response = await fetch(path, { credentials: "same-origin", ...init })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = init.method !== "GET"
    throw lost
  }
  const body: unknown = response.status === 204 ? null : await response.json().catch(() => null)
  if (!response.ok) {
    const code = typeof body === "object" && body !== null && "code" in body && typeof body.code === "string" ? body.code : null
    const failure = new EngineError(response.status, code)
    failure.unknown = init.method !== "GET" && [502, 504].includes(response.status)
    throw failure
  }
  return body
}

export async function getRights(): Promise<Rights> {
  const body = await call(BASE, { method: "GET", headers: { accept: "application/json" } })
  const rights = body as Partial<Rights> | null
  if (!rights || typeof rights.rules_available !== "boolean" || !Array.isArray(rights.rules) || !Array.isArray(rights.workflows) || !Array.isArray(rights.agent_tools) || !Array.isArray(rights.extensions))
    throw new EngineError(200, "réponse illisible")
  return rights as Rights
}

export async function withdrawRule(id: number): Promise<void> {
  await call(`${BASE}/rules/${id}`, { method: "DELETE", headers: { "x-assistant-request": "1" } })
}

export async function withdrawWaiver(id: number): Promise<void> {
  await call(`${BASE}/extensions/${id}`, { method: "DELETE", headers: { "x-assistant-request": "1" } })
}

export async function withdrawWorkflowRight(right: WorkflowRight): Promise<void> {
  await call(`${BASE}/workflows/${encodeURIComponent(right.workflow)}/withdraw`, {
    method: "POST",
    headers: { "content-type": "application/json", "x-assistant-request": "1" },
    body: JSON.stringify({ kind: right.kind, target: right.target }),
  })
}
