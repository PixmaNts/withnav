import type { DefinitionEdit, DefinitionField, DefinitionGroup, DefinitionView } from "./conversation-client"

/**
 * The owner's unsaved edit of one persona's definition, and the rules that keep it honest:
 *
 * - A native group is granted whole (every member, later ones included) or as a selection of names, which never grows
 *   on its own. Unticking one tool of a whole group turns it into a selection of the others, never into "whole minus
 *   one": a narrowing stays a narrowing.
 * - MCP grants are exact server and tool pairs. The server only says which tools are granted, not which a server
 *   offers, so the editor can withdraw a grant and give it back, never add a tool nor grant a server whole.
 * - A field left alone is sent back exactly as read: an unchanged MCP list is the same list, in the same order.
 */
export type GroupDraft = { whole: boolean; granted: string[] }
export type Draft = {
  description: string
  role: string
  model: string | null
  access: string
  root: string | null
  groups: Record<string, GroupDraft>
  mcp: Record<string, string[]>
}

const available = (g: DefinitionGroup) => g.tools.filter((t) => t.available).map((t) => t.name)

export function draftOf(view: DefinitionView): Draft {
  const groups: Record<string, GroupDraft> = {}
  for (const g of view.tools) {
    // A whole group's members are its grant: written as the available ones so a later narrowing starts from them.
    groups[g.id] = g.whole ? { whole: true, granted: available(g) } : { whole: false, granted: g.tools.filter((t) => t.granted).map((t) => t.name) }
  }
  const mcp: Record<string, string[]> = {}
  for (const s of view.mcp.servers) mcp[s.id] = [...s.granted]
  return { description: view.description, role: view.role, model: view.model.configured, access: view.access, root: view.root.configured, groups, mcp }
}

export type GroupState = "all" | "some" | "none"

/** Whole, a selection with at least one tool, or nothing; a group that cannot be whole is "all" when every grantable tool is ticked. */
export function groupState(g: DefinitionGroup, d: GroupDraft): GroupState {
  if (d.whole) return "all"
  if (d.granted.length === 0) return "none"
  if (!g.whole_allowed) {
    const names = available(g)
    return names.length > 0 && names.every((n) => d.granted.includes(n)) ? "all" : "some"
  }
  return "some"
}

/**
 * The group's box: from a selection or nothing to the whole group where the persona may hold it whole, else to every
 * grantable tool by name; from whole (or every tool) to nothing.
 */
export function toggleGroup(g: DefinitionGroup, d: GroupDraft): GroupDraft {
  const names = available(g)
  if (g.whole_allowed) return d.whole ? { whole: false, granted: [] } : { whole: true, granted: names }
  const all = names.length > 0 && names.every((n) => d.granted.includes(n))
  return all ? { whole: false, granted: d.granted.filter((n) => !names.includes(n)) } : { whole: false, granted: [...new Set([...d.granted, ...names])] }
}

/** One tool's box; in a whole group it turns the grant into the selection of the other tools. */
export function toggleTool(g: DefinitionGroup, d: GroupDraft, name: string): GroupDraft {
  if (d.whole) return { whole: false, granted: available(g).filter((n) => n !== name) }
  return d.granted.includes(name) ? { whole: false, granted: d.granted.filter((n) => n !== name) } : { whole: false, granted: [...d.granted, name] }
}

/** Withdraws or gives back one MCP grant; a tool the definition did not grant is never added. */
export function toggleMcp(read: string[], now: string[], tool: string): string[] {
  if (now.includes(tool)) return now.filter((t) => t !== tool)
  return read.includes(tool) ? read.filter((t) => t === tool || now.includes(t)) : now
}

/** A server's box: withdraws every grant, or gives back the ones the definition holds. */
export function toggleServer(read: string[], now: string[]): string[] {
  return now.length > 0 ? [] : [...read]
}

const sameSet = (a: string[], b: string[]) => a.length === b.length && a.every((x) => b.includes(x))
const sameList = (a: string[], b: string[]) => a.length === b.length && a.every((x, i) => x === b[i])

/** The fields the draft changes, in the server's order. */
export function changed(base: Draft, d: Draft): DefinitionField[] {
  const out: DefinitionField[] = []
  if (d.description !== base.description) out.push("description")
  if (d.role !== base.role) out.push("role")
  if ((d.model ?? null) !== (base.model ?? null)) out.push("model")
  if (d.access !== base.access) out.push("access")
  const groupChanged = Object.keys({ ...base.groups, ...d.groups }).some((id) => {
    const a = base.groups[id], b = d.groups[id]
    if (!a || !b) return true
    return a.whole !== b.whole || (!a.whole && !sameSet(a.granted, b.granted))
  })
  if (groupChanged) out.push("tools")
  if (Object.keys({ ...base.mcp, ...d.mcp }).some((id) => !sameList(base.mcp[id] ?? [], d.mcp[id] ?? []))) out.push("mcp")
  if ((d.root ?? null) !== (base.root ?? null)) out.push("root")
  return out
}

/** The whole edit the server wants: every group once, in its order, and the exact MCP grants. */
export function editOf(view: DefinitionView, d: Draft): DefinitionEdit {
  return {
    revision: view.revision,
    description: d.description,
    role: d.role,
    model: d.model,
    access: d.access,
    root: d.root,
    tools: view.tools.map((g) => {
      const gd = d.groups[g.id] ?? { whole: false, granted: [] }
      return { group: g.id, whole: gd.whole, granted: gd.whole ? [] : gd.granted }
    }),
    mcp: view.mcp.servers.map((s) => ({ server: s.id, tools: d.mcp[s.id] ?? [] })).filter((s) => s.tools.length > 0),
  }
}

/** The field names as the owner reads them. */
export const FIELD_FR: Record<DefinitionField, string> = {
  description: "description", role: "rôle", model: "modèle", access: "accès", tools: "droits", mcp: "outils MCP", root: "dossier de travail",
}
export const fieldsFr = (fields: DefinitionField[]) => fields.map((f) => FIELD_FR[f] ?? f).join(", ")
