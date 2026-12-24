import type { DefinitionView, PersonaTools } from "./conversation-client"

/** Bytes looked at to tell a plain text. */
const LOOKED_AT = 64 * 1024

/**
 * Whether a persona's `read` shows `file` as it is: a UTF-8 text, or one of the images it recognises. Told from the
 * first bytes, since a name or a type says nothing sure; `null` when they cannot be read here.
 */
export async function readsAsIs(file: File): Promise<boolean | null> {
  const bytes = await startOf(file)
  if (!bytes) return null
  const head = String.fromCharCode(...bytes.slice(0, 12))
  if (/^(\x89PNG|\xff\xd8\xff|GIF8|RIFF....WEBP)/s.test(head)) return true
  if (head.startsWith("%PDF-") || bytes.includes(0)) return false
  // A character cut by the end of what was looked at is no fault of the text.
  try { new TextDecoder("utf-8", { fatal: true }).decode(bytes, { stream: true }); return true } catch { return false }
}

const startOf = async (file: File) => { try { return new Uint8Array(await file.slice(0, LOOKED_AT).arrayBuffer()) } catch { return null } }

/** The largest file the extension tools read (`MAX_GIVEN` of the host). */
const GIVEN_MAX = 3 * 1024 * 1024

/**
 * Whether the tools that write extensions read `file` although `read` does not: a text in another encoding, as French
 * banks still write their CSV. The composer said that nothing could read a statement they had just opened (2026-12-23).
 */
export async function readsAsGiven(file: File): Promise<boolean> {
  if (file.size > GIVEN_MAX) return false
  const bytes = await startOf(file)
  return !!bytes && !bytes.slice(0, 4096).includes(0) && !String.fromCharCode(...bytes.slice(0, 4)).startsWith("%PDF")
}

/** What may read other files: the shell, and the MCP servers in reach, whose abilities this page does not know. */
export type OtherReaders = { shell: boolean; servers: string[] }

/**
 * From the persona's grants. A running conversation says what it really offers; for another one the shell also needs the
 * full access of the definition, which a read-only persona's grants do not show. `null` until that is known.
 */
export function otherReaders(tools: PersonaTools, access: DefinitionView["access"] | null | undefined): OtherReaders | null {
  const servers = [...new Set(tools.tools.filter((t) => t.server && !["failed", "disabled", "not_declared"].includes(t.server_state ?? "")).map((t) => t.server!))]
  if (!tools.tools.some((t) => t.kind === "native" && t.name === "bash")) return { shell: false, servers }
  const offered = tools.conversation?.live ? tools.conversation.advertised : null
  if (offered) return { shell: offered.includes("bash"), servers }
  return access === undefined ? null : { shell: access === "full", servers }
}
