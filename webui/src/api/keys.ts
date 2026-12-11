import type { MemoryFilter } from "./types";

// Query keys in one place, so mutations invalidate exactly what they change.
export const keys = {
  workspaces: ["workspaces"] as const,
  sessions: (ws: string) => ["sessions", ws] as const,
  session: (id: string) => ["session", id] as const,
  models: (ws: string) => ["models", ws] as const,
  agents: (ws: string, id: string | null) => ["agents", ws, id] as const,
  commands: ["commands"] as const,
  skills: (id: string) => ["skills", id] as const,
  intent: (ws: string) => ["intent", ws] as const,
  context: (id: string) => ["context", id] as const,
  ledger: (id: string) => ["ledger", id] as const,
  sessionMemory: (id: string) => ["memory", "session", id] as const,
  settings: (ws: string) => ["settings", ws] as const,
  layers: (ws: string) => ["layers", ws] as const,
  mcp: ["mcp"] as const,
  memory: ["memory"] as const,
  memoryList: (filter: MemoryFilter) => ["memory", "list", filter] as const,
  memoryItem: (id: string) => ["memory", "item", id] as const,
  needsYou: ["needs-you"] as const,
  projects: ["projects"] as const,
  waiting: ["waiting"] as const,
};
