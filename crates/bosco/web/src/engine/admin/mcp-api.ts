import { noteRefusal } from "../origin-refused-store"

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

/** One entry of a refusal: the reason of a refused declaration, or one user (`persona`, `workflow`) of a server. */
export type McpDetail = { code: string; message: string; path?: string }

export class McpError extends Error {
  constructor(readonly status: number, readonly code: string, readonly details: McpDetail[]) { super(code || String(status)); noteRefusal(code) }
}

export async function mcpRequest(method = "GET", id?: string, body?: object): Promise<McpState> {
  const response = await fetch(`/api/v1/admin/mcp${id === undefined ? "" : `/${encodeURIComponent(id)}`}`, {
    method, credentials: "same-origin",
    ...(body && { headers: { "content-type": "application/json", "x-assistant-request": "1" }, body: JSON.stringify(body) }),
  })
  if (response.ok) return response.json()
  const problem = await response.json().catch(() => null)
  throw new McpError(response.status, problem?.code ?? "", Array.isArray(problem?.errors) ? problem.errors : [])
}

export type McpTool = { name: string; description: string; read_only: boolean }
export type McpTested = { ok: true; tools: McpTool[] } | { ok: false; problem: string }

/** Lists what an HTTP server offers, reached with its references to stored secrets. */
export async function testMcp(server: { url: string; headers: Record<string, string> }): Promise<McpTested> {
  const response = await fetch("/api/v1/admin/mcp-test", {
    method: "POST", credentials: "same-origin",
    headers: { "content-type": "application/json", "x-assistant-request": "1" }, body: JSON.stringify(server),
  })
  if (response.ok) return response.json()
  const problem = await response.json().catch(() => null)
  throw new McpError(response.status, problem?.code ?? "", Array.isArray(problem?.errors) ? problem.errors : [])
}
