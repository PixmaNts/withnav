import { useSyncExternalStore } from "react"
import { EMPTY_DRAFT, type ComposerDraft, type ComposerDrafts } from "@withnav/chat"
import { createChannel } from "../store"

/**
 * What the owner has written and not sent, by conversation: text and attachments follow the conversation, whichever
 * chat shows it and whether any does. Kept in the page's memory only, never stored.
 */
const drafts = new Map<string, ComposerDraft>()
/** A conversation created from an unsaved one keeps that one's key. */
const taken = new Map<string, string>()
/** The drafts whose message may already have left: the warning stays as long as the text it is about. */
const doubts = new Map<string, string>()
/** How many times each unsaved identity was created: the next conversation under it starts with another key. */
const made = new Map<string, number>()
const channel = createChannel()
const changed = channel.emit
const subscribe = channel.subscribe

export const composerDrafts: ComposerDrafts = {
  subscribe,
  read: (key) => drafts.get(key) ?? EMPTY_DRAFT,
  write: (key, change) => {
    const next = change(drafts.get(key) ?? EMPTY_DRAFT)
    drafts.set(key, next)
    if (!next.text && !next.files.length) doubts.delete(key)
    changed()
  },
  detach: (file) => {
    for (const [key, draft] of drafts) if (draft.files.includes(file)) drafts.set(key, { ...draft, files: draft.files.filter((f) => f !== file) })
    changed()
  },
}

function draftKey(persona: string, id: string | null, fresh = 0) {
  if (id) return taken.get(`${persona}/${id}`) ?? `${persona}/${id}`
  const unsaved = `${persona}/new:${fresh}`
  return `${unsaved}:${made.get(unsaved) ?? 0}`
}
export const useDraftKey = (persona: string, id: string | null, fresh?: number) => useSyncExternalStore(subscribe, () => draftKey(persona, id, fresh))

/** The draft `key` of an unsaved conversation becomes that of the conversation `id`, created from it. */
export function adoptDraft(persona: string, id: string, key: string) {
  taken.set(`${persona}/${id}`, key)
  const unsaved = key.slice(0, key.lastIndexOf(":"))
  made.set(unsaved, (made.get(unsaved) ?? 0) + 1)
  changed()
}

/** Warns on the draft of the conversation `id`, wherever it is shown and whenever it is shown again. */
export function warnDraft(persona: string, id: string, warning: string) {
  doubts.set(draftKey(persona, id), warning)
  changed()
}
export const useDraftWarning = (key: string) => useSyncExternalStore(subscribe, () => doubts.get(key))

export function dropDraft(persona: string, id: string) {
  doubts.delete(draftKey(persona, id))
  drafts.delete(draftKey(persona, id))
  changed()
}
