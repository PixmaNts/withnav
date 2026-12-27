import { useEffect, useSyncExternalStore } from "react"
import { listPersonas, type PersonaEntry } from "./conversation-client"

/**
 * The names the owner gave the personas, as the host lists them. The id stays what every link, request and stored
 * record uses; only what is read on the page changes. Every screen takes its names from here.
 */
type Named = PersonaEntry & { name?: string | null }

/** How the page names each built-in persona the owner did not rename; another one is named by its id. */
const NAMES: Record<string, string> = { coordinator: "Coordinateur", budget: "Budget", ops: "Ops", shopper: "Shopper" }
const given = new Map<string, string>()
let version = 0
const readers = new Set<() => void>()
const subscribe = (reader: () => void) => { readers.add(reader); return () => { readers.delete(reader) } }
const changed = () => { version++; for (const reader of readers) reader() }

export function setNames(personas: Named[]) {
  given.clear()
  for (const p of personas) if (p.name) given.set(p.id, p.name)
  changed()
}
export function setName(persona: string, name: string | null | undefined) {
  if (name) given.set(persona, name)
  else given.delete(persona)
  changed()
}
/** The persona's displayed name, else the one the page gives its id. */
export const nameOf = (persona: string) => given.get(persona) ?? NAMES[persona] ?? (persona.charAt(0).toUpperCase() + persona.slice(1))

/** The personas the host serves, read once per page. */
let ids: string[] = []
let roster: Promise<void> | null = null
/** The personas served, their names loaded for {@link nameOf}; the caller is drawn again when either changes. */
export function usePersonaIds(onSignedOut: () => void): string[] {
  useSyncExternalStore(subscribe, () => version, () => version)
  useEffect(() => {
    roster ??= listPersonas(onSignedOut).then((list) => { ids = list.map((p) => p.id); setNames(list) }, () => { roster = null })
  }, [onSignedOut])
  return ids
}
