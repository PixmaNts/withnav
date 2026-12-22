import { nameOf as builtinName } from "./persona"

/**
 * The names the owner gave the personas, as the host lists them. The id stays what every link, request and stored
 * record uses; only what is read on the page changes.
 */
const given = new Map<string, string>()

export function setNames(personas: { id: string; name?: string | null }[]) {
  given.clear()
  for (const p of personas) if (p.name) given.set(p.id, p.name)
}
export function setName(persona: string, name: string | null | undefined) {
  if (name) given.set(persona, name)
  else given.delete(persona)
}
/** The persona's displayed name, else the one the page gives its id. */
export const nameOf = (persona: string) => given.get(persona) ?? builtinName(persona)
