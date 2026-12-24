import { useSyncExternalStore } from "react"
import { EMPTY_DRAFT, type ComposerDraft, type ComposerDrafts } from "@withnav/chat"

/**
 * What the owner has written and not sent, by conversation: text and attachments follow the conversation, whichever
 * chat shows it and whether any does. Kept in the page's memory only, never stored.
 */
const drafts = new Map<string, ComposerDraft>()
/** A conversation created from a persona's « Nouvelle conversation » keeps that draft's key. */
const taken = new Map<string, string>()
/** How many of each persona's new conversations were created: the next one starts under another key. */
const made = new Map<string, number>()
const listeners = new Set<() => void>()
const changed = () => listeners.forEach((l) => l())
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }

export const composerDrafts: ComposerDrafts = {
  subscribe,
  read: (key) => drafts.get(key) ?? EMPTY_DRAFT,
  write: (key, change) => { drafts.set(key, change(drafts.get(key) ?? EMPTY_DRAFT)); changed() },
  detach: (file) => {
    for (const [key, draft] of drafts) if (draft.files.includes(file)) drafts.set(key, { ...draft, files: draft.files.filter((f) => f !== file) })
    changed()
  },
}

const draftKey = (persona: string, id: string | null) => (id ? taken.get(`${persona}/${id}`) ?? `${persona}/${id}` : `${persona}/new:${made.get(persona) ?? 0}`)
export const useDraftKey = (persona: string, id: string | null) => useSyncExternalStore(subscribe, () => draftKey(persona, id))

/** The new conversation's draft becomes that of the conversation just created. */
export function adoptDraft(persona: string, id: string) {
  taken.set(`${persona}/${id}`, draftKey(persona, null))
  made.set(persona, (made.get(persona) ?? 0) + 1)
  changed()
}

export function dropDraft(persona: string, id: string) {
  drafts.delete(draftKey(persona, id))
  changed()
}
