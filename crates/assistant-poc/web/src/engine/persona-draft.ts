import type { DefinitionEdit, DefinitionField, DefinitionGroup, DefinitionServer, DefinitionView } from "./conversation-client"

/**
 * The owner's unsaved edit of one persona's definition, and the rules that keep it honest. A native group and an MCP
 * server follow the same rule, the owner's: a grant is whole (every tool, later ones included) or a list of exact names,
 * which never takes in a tool added later.
 *
 * - Reading never widens: a stored list stays a list, even when it names every tool offered today.
 * - Ticking the last missing tool of a complete, known list is the owner granting the whole group or server, where it
 *   may be granted whole. Unticking one tool of a whole grant leaves the exact names of the others.
 * - An MCP server's offer is read live: while it cannot be reached (`offered` null) its granted names are kept as they
 *   are, can be withdrawn and given back, and nothing new can be ticked.
 * - A field left alone is sent back as read: a server's exact names, including names it no longer offers, stay.
 */
export type GroupDraft = { whole: boolean; granted: string[] }
export type ServerDraft = { whole: boolean; tools: string[] }
/** One optional numeric limit as the input holds it: blank inherits, invalid is distinct from blank. */
export type LimitDraft = { text: string; invalid: boolean }
/** A definition's fields, the displayed name among them (absent from an older host). */
export type DraftField = DefinitionField | "name"
/** The displayed name a definition or an edit holds; `null` shows the id. */
export type Named = { name?: string | null }
/** The most characters of a displayed name. */
export const MAX_NAME_CHARS = 60

export type Draft = {
  name: string
  description: string
  role: string
  model: string | null
  access: string
  root: string | null
  groups: Record<string, GroupDraft>
  mcp: Record<string, ServerDraft>
  memory: boolean
  autoTasks: boolean
  autoConcurrent: LimitDraft
  autoPerHour: LimitDraft
}

export const LIMIT_MESSAGE = "Saisissez un entier de 1 à 100, ou laissez vide pour hériter de la limite globale."

export const limitOf = (value: number | null | undefined): LimitDraft => ({
  text: value === null || value === undefined ? "" : String(value),
  invalid: false,
})

/** The limit a draft sets: null inherits; `undefined` refuses an invalid or out-of-range value. */
export function limitValue(limit: LimitDraft): number | null | undefined {
  if (limit.invalid) return undefined
  const text = limit.text.trim()
  if (text === "") return null
  if (!/^[0-9]+$/.test(text)) return undefined
  const value = Number(text)
  return Number.isInteger(value) && value >= 1 && value <= 100 ? value : undefined
}

/** Why a limit cannot be saved, or null when blank inherits or it is a whole number from 1 to 100. */
export const limitError = (limit: LimitDraft): string | null =>
  limitValue(limit) === undefined ? LIMIT_MESSAGE : null

/** Reads a number input as a limit draft, keeping browser `badInput` distinct from a genuine blank. */
export function readLimitInput(input: HTMLInputElement): LimitDraft {
  const text = input.value
  if (input.validity?.badInput === true) return { text, invalid: true }
  return { text, invalid: limitValue({ text, invalid: false }) === undefined }
}

const available = (g: DefinitionGroup) => g.tools.filter((t) => t.available).map((t) => t.name)

export function draftOf(view: DefinitionView & Named): Draft {
  const groups: Record<string, GroupDraft> = {}
  for (const g of view.tools) {
    // A whole group's members are its grant: written as the available ones so a later narrowing starts from them.
    groups[g.id] = g.whole ? { whole: true, granted: available(g) } : { whole: false, granted: g.tools.filter((t) => t.granted).map((t) => t.name) }
  }
  const mcp: Record<string, ServerDraft> = {}
  for (const s of view.mcp.servers) mcp[s.id] = s.whole ? { whole: true, tools: [] } : { whole: false, tools: [...s.granted] }
  return {
    name: view.name ?? "",
    description: view.description, role: view.role, model: view.model.configured, access: view.access, root: view.root.configured, groups, mcp,
    memory: view.memory === true, autoTasks: view.auto_tasks === true,
    autoConcurrent: limitOf(view.auto_tasks_concurrent), autoPerHour: limitOf(view.auto_tasks_per_hour),
  }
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

/**
 * One tool's box. In a whole group it leaves the exact names of the others; ticking the last missing tool of a group
 * the persona may hold whole grants it whole.
 */
export function toggleTool(g: DefinitionGroup, d: GroupDraft, name: string): GroupDraft {
  if (d.whole) return { whole: false, granted: available(g).filter((n) => n !== name) }
  if (d.granted.includes(name)) return { whole: false, granted: d.granted.filter((n) => n !== name) }
  const granted = [...d.granted, name]
  const names = available(g)
  if (g.whole_allowed && names.length > 0 && names.every((n) => granted.includes(n))) return { whole: true, granted: names }
  return { whole: false, granted }
}

/**
 * Whether the server may be granted whole in this edit: the server accepts it for a server persona-mcp.json declares,
 * or one already granted whole.
 */
export const wholeAllowed = (s: DefinitionServer) => s.declared || s.whole

/** The tools a server's list shows: what it offers now, then the granted names it does not offer (or while offline). */
export function serverTools(s: DefinitionServer, d: ServerDraft): string[] {
  const out = [...(s.offered ?? [])]
  for (const t of [...s.granted, ...d.tools]) if (!out.includes(t)) out.push(t)
  return out
}

export function serverState(d: ServerDraft): GroupState {
  return d.whole ? "all" : d.tools.length > 0 ? "some" : "none"
}

/**
 * The server's box: from whole to nothing; from a selection to nothing; from nothing to the whole server where it may be
 * granted whole, else back to the names the definition grants.
 */
export function toggleServer(s: DefinitionServer, d: ServerDraft): ServerDraft {
  if (d.whole || d.tools.length > 0) return { whole: false, tools: [] }
  if (wholeAllowed(s)) return { whole: true, tools: [] }
  return { whole: false, tools: [...s.granted] }
}

/**
 * One MCP tool's box. Unticking one of a whole server leaves the exact names of what it offers now (impossible while
 * it is offline: the list is unknown). Ticking adds a tool the server offers or a name the definition granted; ticking
 * the last missing tool of a complete offer grants the server whole.
 */
export function toggleServerTool(s: DefinitionServer, d: ServerDraft, tool: string): ServerDraft {
  if (d.whole) return s.offered ? { whole: false, tools: s.offered.filter((t) => t !== tool) } : d
  if (d.tools.includes(tool)) return { whole: false, tools: d.tools.filter((t) => t !== tool) }
  if (!(s.offered?.includes(tool) || s.granted.includes(tool))) return d
  const tools = [...d.tools, tool]
  if (wholeAllowed(s) && s.offered && s.offered.length > 0 && s.offered.every((t) => tools.includes(t))) return { whole: true, tools: [] }
  return { whole: false, tools }
}

/** Whether a tool's box can change: offered now, granted by name, or (in a whole grant) listed while reachable. */
export function serverToolEnabled(s: DefinitionServer, d: ServerDraft, tool: string): boolean {
  if (d.whole) return s.offered !== null
  return d.tools.includes(tool) || !!s.offered?.includes(tool) || s.granted.includes(tool)
}

const sameSet = (a: string[], b: string[]) => a.length === b.length && a.every((x) => b.includes(x))

const groupChanged = (a: GroupDraft | undefined, b: GroupDraft | undefined) =>
  !a || !b || a.whole !== b.whole || (!a.whole && !sameSet(a.granted, b.granted))
const serverChanged = (a: ServerDraft | undefined, b: ServerDraft | undefined) => {
  const x = a ?? { whole: false, tools: [] }, y = b ?? { whole: false, tools: [] }
  return x.whole !== y.whole || (!x.whole && !sameSet(x.tools, y.tools))
}

/** The fields the draft changes, in the server's order. */
export function changed(base: Draft, d: Draft): DraftField[] {
  const out: DraftField[] = []
  if (d.name.trim() !== base.name) out.push("name")
  if (d.description !== base.description) out.push("description")
  if (d.role !== base.role) out.push("role")
  if ((d.model ?? null) !== (base.model ?? null)) out.push("model")
  if (d.access !== base.access) out.push("access")
  if (Object.keys({ ...base.groups, ...d.groups }).some((id) => groupChanged(base.groups[id], d.groups[id]))) out.push("tools")
  if (Object.keys({ ...base.mcp, ...d.mcp }).some((id) => serverChanged(base.mcp[id], d.mcp[id]))) out.push("mcp")
  if ((d.root ?? null) !== (base.root ?? null)) out.push("root")
  if (d.memory !== base.memory) out.push("memory")
  if (d.autoTasks !== base.autoTasks) out.push("auto_tasks")
  if (d.autoConcurrent.text !== base.autoConcurrent.text || d.autoConcurrent.invalid !== base.autoConcurrent.invalid) out.push("auto_tasks_concurrent")
  if (d.autoPerHour.text !== base.autoPerHour.text || d.autoPerHour.invalid !== base.autoPerHour.invalid) out.push("auto_tasks_per_hour")
  return out
}

/**
 * Whether the draft grants any MCP tool the base did not: a new whole server, a new name, or a list widened to whole.
 * Such a grant waits for the assistant's next start; a withdrawal is refused from the next use on.
 */
export function mcpAdds(base: Draft, d: Draft): boolean {
  return Object.entries(d.mcp).some(([id, now]) => {
    const was = base.mcp[id] ?? { whole: false, tools: [] }
    if (now.whole) return !was.whole
    return !was.whole && now.tools.some((t) => !was.tools.includes(t))
  })
}

/** The whole edit the server wants: every group once, in its order, and each server granted whole or by name. */
export function editOf(view: DefinitionView & Named, d: Draft): DefinitionEdit & Named {
  const concurrent = limitValue(d.autoConcurrent)
  const perHour = limitValue(d.autoPerHour)
  if (concurrent === undefined || perHour === undefined) throw new Error("invalid automatic task limit")
  return {
    revision: view.revision,
    // Sent only when the owner changed it, as the switches below; blank shows the id.
    ...(d.name.trim() !== (view.name ?? "") ? { name: d.name.trim() || null } : {}),
    description: d.description,
    role: d.role,
    model: d.model,
    access: d.access,
    root: d.root,
    tools: view.tools.map((g) => {
      const gd = d.groups[g.id] ?? { whole: false, granted: [] }
      return { group: g.id, whole: gd.whole, granted: gd.whole ? [] : gd.granted }
    }),
    mcp: view.mcp.servers.flatMap((s): DefinitionEdit["mcp"] => {
      const sd = d.mcp[s.id] ?? { whole: false, tools: [] }
      if (sd.whole) return [{ server: s.id, whole: true, tools: [] }]
      return sd.tools.length > 0 ? [{ server: s.id, whole: false, tools: sd.tools }] : []
    }),
    // Sent only when the owner turned it: an edit of anything else never touches the memory switch.
    ...(d.memory !== (view.memory === true) ? { memory: d.memory } : {}),
    // The same rule for automatic tasks and their per-persona limits; null clears a limit.
    ...(d.autoTasks !== (view.auto_tasks === true) ? { auto_tasks: d.autoTasks } : {}),
    ...(concurrent !== (view.auto_tasks_concurrent ?? null) ? { auto_tasks_concurrent: concurrent } : {}),
    ...(perHour !== (view.auto_tasks_per_hour ?? null) ? { auto_tasks_per_hour: perHour } : {}),
  }
}

/** The field names as the owner reads them. */
export const FIELD_FR: Record<DraftField, string> = {
  name: "nom affiché",
  description: "description", role: "rôle", model: "modèle", access: "accès", tools: "droits", mcp: "outils MCP", root: "dossier de travail", memory: "mémoire", auto_tasks: "tâches automatiques",
  auto_tasks_concurrent: "tâches simultanées", auto_tasks_per_hour: "tâches par heure",
}
export const fieldsFr = (fields: DraftField[]) => fields.map((f) => FIELD_FR[f] ?? f).join(", ")
