import type { Envelope, SessionView } from "@withnav/chat"
import { toolName } from "./conversation-client"

/** What one change of a conversation's tools did, and the turn it came before. */
export type ToolsReport = { seq: number; turn: string | null; lists: { word: string; found: string[]; more: number }[] }

const WORDS = [["added", "Ajouté"], ["removed", "Retiré"], ["changed", "Modifié"], ["warnings", "Avertissement"]] as const

/** `reports` with what `envelope` says: a change of tools, or the turn a change came before. */
export function toolsReports(reports: ToolsReport[], envelope: Envelope): ToolsReport[] {
  const p = envelope.payload as { name?: unknown; turn_id?: unknown; data?: Record<string, unknown> } | null
  if (envelope.kind === "command.result" && p?.name === "tools_changed") {
    const lists = WORDS.flatMap(([key, word]) => {
      const value = p.data?.[key], more = p.data?.[`${key}_more`]
      const found = Array.isArray(value) ? value.filter((v): v is string => typeof v === "string") : []
      return found.length ? [{ word, found: found.map(toolName), more: typeof more === "number" ? more : 0 }] : []
    })
    return reports.some((r) => r.seq === envelope.seq) || lists.length === 0 ? reports : [...reports, { seq: envelope.seq, turn: null, lists }]
  }
  if (envelope.kind === "turn.start" && typeof p?.turn_id === "string") {
    const turn = p.turn_id
    return reports.some((r) => r.turn === null && r.seq < envelope.seq) ? reports.map((r) => (r.turn === null && r.seq < envelope.seq ? { ...r, turn } : r)) : reports
  }
  return reports
}

function sentence(r: ToolsReport): string {
  const parts = r.lists.map((l) => ` ${l.word}${l.found.length + l.more > 1 ? "s" : ""} : ${l.found.join(", ")}${l.more ? `, et ${l.more} de plus` : ""}.`)
  return `Les outils de cette conversation ont changé.${parts.join("")}`
}

/** `view` with one line per change of tools, before the turn that first had them. */
export function withToolsChanged(view: SessionView, reports: ToolsReport[]): SessionView {
  const known = reports.filter((r) => view.lastSeq !== null && r.seq <= view.lastSeq)
  if (known.length === 0) return view
  const items = [...view.items]
  for (const report of known) {
    const at = items.findIndex((i) => i.kind === "turn" && report.turn !== null && (i.turnId === report.turn || i.key === `turn:${report.turn}`))
    items.splice(at < 0 ? items.length : at, 0, { kind: "notice", key: `tools:${report.seq}`, tone: "info", text: sentence(report) })
  }
  return { ...view, items }
}
