import { ask, type Method } from "../api"

export type McpServer = {
  id: string; type: "http" | "stdio"; enabled: boolean; origin: string | null; program: string | null
  command: string[] | null
  headers: { name: string; set: boolean }[]; env: { name: string; set: boolean }[]
  startup_timeout_ms: number | null; call_timeout_ms: number | null
  /** A reference of this server cannot be resolved now: why, and the secret it names when that is the cause. */
  unresolved?: { code: string; secret: string | null } | null
}

export type McpState = {
  revision: string; applies: "next_message"; servers: McpServer[]
  /** After a change: the personas that could not take it up, and why. */
  not_in_service?: { persona: string; server: string | null; why: string; kept_former: boolean }[]
}

export const mcpRequest = (method: Method = "GET", id?: string, body?: object) =>
  ask<McpState>(method, `/api/v1/admin/mcp${id === undefined ? "" : `/${encodeURIComponent(id)}`}`, body)

export type McpTool = { name: string; description: string; read_only: boolean }
export type McpTested = { ok: true; tools: McpTool[] } | { ok: false; problem: string }

/** Lists what an HTTP server offers, reached with its references to stored secrets. */
export const testMcp = (server: { url: string; headers: Record<string, string> }) => ask<McpTested>("POST", "/api/v1/admin/mcp-test", server)
