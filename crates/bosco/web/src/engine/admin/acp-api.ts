import { ask, type Method } from "../api"

/** What the last successful try of an agent answered (crates/bosco/src/acp_agents.rs). */
export type AcpTried = { agent: string | null; version: string | null; modes: string[]; bypass: boolean; sign_in_needed: boolean; at: number }
export type AcpStart = { command: string[]; folder: string; env: Record<string, string> }
export type AcpDeclared = AcpStart & { id: string; name: string; mode: string }
/** The latest try of this command, folder and environment, when it failed. */
export type AcpFailed = { at: number; problem: string; detail: string }
export type AcpAgent = AcpDeclared & { enabled: boolean; tried?: AcpTried | null; failed?: AcpFailed | null }
export type AcpState = { revision: string; agents: AcpAgent[] }
export type AcpTested = { ok: true; path: string; tried: AcpTried } | { ok: false; problem: string; detail: string }

export const acpRequest = (method: Method = "GET", id?: string, body?: object) =>
  ask<AcpState>(method, `/api/v1/admin/acp-agents${id === undefined ? "" : `/${encodeURIComponent(id)}`}`, body)

/** Aborting `signal` gives the request up, which stops the agent's process. */
export const tryAcp = ({ command, folder, env }: AcpStart, signal: AbortSignal) =>
  ask<AcpTested>("POST", "/api/v1/admin/acp-agents-test", { command, folder, env }, { signal })
