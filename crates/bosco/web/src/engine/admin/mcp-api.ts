import { ask, type Method } from "../api"

/** A server's declaration as the service takes it, whole. */
export type McpDeclaration = {
  type: "http" | "stdio"; enabled: boolean; command: string[] | null
  /** Each value is a reference. `null`: the file holds something else, which is not shown and is kept. */
  headers: Record<string, string | null>; env: Record<string, string | null>
  startup_timeout_ms: number | null; call_timeout_ms: number | null
  /** Absent keeps the stored address. */
  url?: string
}

/** A listed server: its declaration, the address seen by its origin only. */
export type McpServer = Omit<McpDeclaration, "url"> & {
  id: string; origin: string | null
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
