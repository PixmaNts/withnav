// Copied from webui/src/session/outcome.ts (WithNav browser client), the reference projection of the
// session event wire; keep it in step with that file rather than diverging here.

// A server command's outcome as the short text the transcript shows: the
// client's own wording over the `command.result` data, like the terminal
// client (`crates/withnav-client-state/src/command.rs`). Selection switches return null: their
// `model.changed` event already says what changed.

import { tokens } from "./reducer";

/** The item a `/remember` result stored, for the transcript's "Remembered" line; null when the result holds none. */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export function remembered(data: any): { itemId: string; version: number; title: string; scope: string; notice?: string } | null {
  const item = data?.item;
  if (typeof item?.id !== "string" || typeof item?.current?.title !== "string" || typeof item?.current_version !== "number") return null;
  const scope = typeof data.scope_label === "string" ? data.scope_label : typeof item.scope === "string" ? item.scope : "";
  return { itemId: item.id, version: item.current_version, title: item.current.title, scope, notice: typeof data.notice === "string" ? data.notice : undefined };
}

/** The note a finished goal check queued for the agent; null when it queued none. */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export function goalNote(data: any): { text: string; revision: number } | null {
  if (data?.note_sent !== true || typeof data.note !== "string" || !data.note) return null;
  return { text: data.note, revision: typeof data.revision === "number" ? data.revision : 0 };
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
export function outcomeText(name: string, ok: boolean, data: any, error?: string): string | null {
  if (!ok) return error || "the command failed";
  if (!data || typeof data !== "object") return null;
  if (data.applies === "now") return null;
  if (data.applies === "after_turn" || data.applies === "next_turn") return "accepted, applies when this turn ends";
  const text = (key: string) => (typeof data[key] === "string" ? data[key] : "");
  switch (name) {
    case "remember":
    case "forget":
    case "memory": {
      const render = (item: { id: string; current_version: number; current: { title: string } }) =>
        `${item.current.title} · ${item.id} v${item.current_version}`;
      if (data.item?.current) return `${name === "remember" ? "Remembered" : name === "forget" ? "Forgot" : "Memory"} "${data.item.current.title}" · ${data.scope_label ?? data.item.scope} · ${data.item.id} v${data.item.current_version}${data.notice ? `\n${data.notice}` : ""}`;
      if (Array.isArray(data.items)) return data.items.length ? data.items.map(render).join("\n") : "No memory items.";
      if (Array.isArray(data.versions)) return data.versions.map((v: { version: number; change: string; title: string }) => `v${v.version} · ${v.change} · ${v.title}`).join("\n");
      return JSON.stringify(data);
    }
    case "help":
      return Array.isArray(data.commands)
        // eslint-disable-next-line @typescript-eslint/no-explicit-any
        ? data.commands.map((c: any) => `/${c.name}${c.args_hint ? ` ${c.args_hint}` : ""} · ${c.description}`).join("\n")
        : null;
    case "model":
      return `${text("model") || "unknown"}${data.variant ? ` · ${data.variant}` : ""}${typeof data.window === "number" ? ` · window ${tokens(data.window)}` : ""}`;
    case "context":
      if (typeof data.estimate_total !== "number" || typeof data.window !== "number") return null;
      return `about ${tokens(data.estimate_total)} of ${tokens(data.window)} · ${data.percent ?? "?"}%${typeof data.input_budget === "number" ? ` · input budget ${tokens(data.input_budget)}` : ""}`;
    case "variant": {
      const offered: string[] = Array.isArray(data.offered) ? data.offered.filter((v: unknown) => typeof v === "string") : [];
      return `variant ${data.variant ?? "off"} · ${offered.length ? `on offer: ${offered.join(", ")}` : "this model has no variants"}`;
    }
    case "agent":
      if (data.changed === true) return null;
      if (Array.isArray(data.agents))
        // eslint-disable-next-line @typescript-eslint/no-explicit-any
        return [`agent ${text("agent")}`, ...data.agents.map((a: any) => `${a.id} · ${a.description || a.mode}`)].join("\n");
      return `agent ${text("agent")}`;
    case "mcp_tools": {
      const names = (key: string): string => {
        const listed: string[] = Array.isArray(data[key]) ? data[key].filter((v: unknown) => typeof v === "string") : [];
        const more = typeof data[`${key}_more`] === "number" ? data[`${key}_more`] : 0;
        return listed.length ? `${listed.join(", ")}${more ? `, and ${more} more` : ""}` : "";
      };
      return ["added", "removed", "warnings"].filter((key) => names(key)).map((key) => `MCP tools ${key}: ${names(key)}`).join("\n") || null;
    }
    case "stop":
      return "stopped";
    case "new":
      return null;
    case "compact":
      return null;
    default:
      return null;
  }
}
