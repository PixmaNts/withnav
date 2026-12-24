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

/** A server as the Coordinator's sheet sends it: the token travels in this body only. */
export type McpSheetServer = { id: string; url: string; headers: Record<string, string>; token_header?: string; token?: string }
export type McpTool = { name: string; description: string; read_only: boolean }
export type McpHolder = { persona: string; tools: string[]; whole: boolean }
export type McpTested = { ok: true; tools: McpTool[]; holders?: McpHolder[]; workflows?: string[] } | { ok: false; problem: string }
export type McpInstall = McpSheetServer & { revision: string; persona: string; tools: string[]; replace: boolean }
export type McpInstalled = { id: string; secret: string | null; not_in_service?: McpState["not_in_service"] }

async function post<T>(path: string, body: object): Promise<T> {
  const response = await fetch(path, {
    method: "POST", credentials: "same-origin",
    headers: { "content-type": "application/json", "x-assistant-request": "1" }, body: JSON.stringify(body),
  })
  if (response.ok) return response.json()
  const problem = await response.json().catch(() => null)
  throw new McpError(response.status, problem?.code ?? "", Array.isArray(problem?.errors) ? problem.errors : [])
}

export const testMcp = (server: McpSheetServer) => post<McpTested>("/api/v1/admin/mcp-test", server)
export const installMcp = (body: McpInstall) => post<McpInstalled>("/api/v1/admin/mcp-install", body)
