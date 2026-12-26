import { useSyncExternalStore } from "react"
import type { SessionView } from "@withnav/chat"

/**
 * The drafts the Coordinator proposes in a conversation: how one is read from a tool call, and how the page remembers
 * what the owner did with it. Each kind of draft keeps its own fields and sheet.
 */

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)

/**
 * The drafts `tool` returned in a conversation, oldest first. Only the result of a successful call that says it saved
 * nothing is read, never what the model says about it.
 */
export function proposedBy(view: SessionView, tool: string): { call: string; draft: Record<string, unknown> }[] {
  const out: { call: string; draft: Record<string, unknown> }[] = []
  for (const call of Object.values(view.tools)) {
    if (call.name !== tool || call.status !== "ok" || !call.output) continue
    let parsed: unknown
    try { parsed = JSON.parse(call.output) } catch { continue }
    if (!isObject(parsed) || parsed.saved !== false || !isObject(parsed.draft)) continue
    out.push({ call: call.id, draft: parsed.draft })
  }
  return out
}

/**
 * What became of each draft in this browser, kept under `storageKey` per conversation and tool call, so a draft already
 * decided is never offered again, here or after a reload. `restore` reads back what was stored.
 */
export function keptPerDraft<T>(storageKey: string, restore: (stored: unknown) => Record<string, T>) {
  const listeners = new Set<() => void>()
  let cache: Record<string, T> | null = null
  const all = () => {
    if (cache) return cache
    let stored: unknown = {}
    try { stored = JSON.parse(localStorage.getItem(storageKey) ?? "{}") } catch { /* unreadable: nothing is known */ }
    cache = restore(stored)
    return cache
  }
  const draftKey = (conversation: string, call: string) => `${conversation}:${call}`
  const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }
  return {
    useAll: () => useSyncExternalStore(subscribe, all, all),
    of: (kept: Record<string, T>, conversation: string, call: string): T | undefined => kept[draftKey(conversation, call)],
    /** Keeps `outcome` for a draft, or forgets it with null. */
    record(conversation: string, call: string, outcome: T | null) {
      const next = { ...all() }
      if (outcome === null) delete next[draftKey(conversation, call)]
      else next[draftKey(conversation, call)] = outcome
      cache = next
      try { localStorage.setItem(storageKey, JSON.stringify(next)) } catch { /* private mode: kept for this page only */ }
      listeners.forEach((l) => l())
    },
  }
}

/** What became of a draft in this browser: saved, created, dismissed, or sent with no readable answer. */
export type DraftOutcome = "saved" | "created" | "dismissed" | "unknown"

// One memory for the persona, settings, MCP and agent drafts; only ids and outcomes are stored, never a definition.
// The key is named after the first kind that used it and stays, or decided drafts would be offered again.
const outcomes = keptPerDraft<DraftOutcome>("assistant.persona-drafts", (stored) => stored as Record<string, DraftOutcome>)
export const useDraftOutcomes = outcomes.useAll
export const outcomeOf = outcomes.of
export const record = (conversation: string, call: string, outcome: DraftOutcome) => outcomes.record(conversation, call, outcome)
