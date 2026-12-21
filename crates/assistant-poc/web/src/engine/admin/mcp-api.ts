export type McpServer = {
  id: string; type: "http" | "stdio"; enabled: boolean; origin: string | null; program: string | null
  command: string[] | null
  headers: { name: string; set: boolean }[]; env: { name: string; set: boolean }[]
  startup_timeout_ms: number | null; call_timeout_ms: number | null
}

export type McpState = { revision: string; applies: "restart"; servers: McpServer[] }

export class McpError extends Error {
  constructor(readonly status: number, readonly code: string, message: string) { super(message) }
}

export async function mcpRequest(method = "GET", id?: string, body?: object): Promise<McpState> {
  const response = await fetch(`/api/v1/admin/mcp${id === undefined ? "" : `/${encodeURIComponent(id)}`}`, {
    method, credentials: "same-origin",
    ...(body && { headers: { "content-type": "application/json", "x-assistant-request": "1" }, body: JSON.stringify(body) }),
  })
  if (response.ok) return response.json()
  const result = await response.json().catch(() => null)
  throw new McpError(response.status, result?.code ?? "", result?.diagnostics?.[0]?.message ?? "")
}
