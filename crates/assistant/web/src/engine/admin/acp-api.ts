import { McpError } from "./mcp-api"

/** What the last successful try of an agent answered (crates/assistant/src/acp_agents.rs). */
export type AcpTried = { agent: string | null; version: string | null; modes: string[]; bypass: boolean; sign_in_needed: boolean; at: number }
export type AcpStart = { command: string[]; folder: string; env: Record<string, string> }
export type AcpDeclared = AcpStart & { id: string; name: string; mode: string }
/** The latest try of this command, folder and environment, when it failed. */
export type AcpFailed = { at: number; problem: string; detail: string }
export type AcpAgent = AcpDeclared & { enabled: boolean; tried?: AcpTried | null; failed?: AcpFailed | null }
export type AcpState = { revision: string; agents: AcpAgent[] }
export type AcpTested = { ok: true; path: string; tried: AcpTried } | { ok: false; problem: string; detail: string }

/** A refusal of these routes: `details[0].message` holds the reason of an `acp_invalid`. */
export const AcpError = McpError

async function call<T>(path: string, method: string, body?: object, signal?: AbortSignal): Promise<T> {
  const response = await fetch(path, {
    method, credentials: "same-origin", signal,
    ...(body && { headers: { "content-type": "application/json", "x-assistant-request": "1" }, body: JSON.stringify(body) }),
  })
  if (response.ok) return response.json()
  const problem = await response.json().catch(() => null)
  throw new AcpError(response.status, problem?.code ?? "", Array.isArray(problem?.errors) ? problem.errors : [])
}

export const acpRequest = (method = "GET", id?: string, body?: object) =>
  call<AcpState>(`/api/v1/admin/acp-agents${id === undefined ? "" : `/${encodeURIComponent(id)}`}`, method, body)

/** Aborting `signal` gives the request up, which stops the agent's process. */
export const tryAcp = ({ command, folder, env }: AcpStart, signal: AbortSignal) =>
  call<AcpTested>("/api/v1/admin/acp-agents-test", "POST", { command, folder, env }, signal)
