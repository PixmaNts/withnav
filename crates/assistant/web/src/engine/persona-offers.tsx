import { useCallback, useEffect, useState, useSyncExternalStore } from "react"
import { Button } from "@/components/ui/button"
import { Callout } from "../ui"
import { HttpError } from "@withnav/chat"
import { answerPersonaUpdate, personaUpdates, type PersonaUpdate } from "./conversation-client"
import { DEFINITION_SAVED } from "./persona-drafts"
import { nameOf } from "./persona-names"

/**
 * What an update of Bosco brings to a built-in persona whose definition the owner keeps
 * (crates/assistant/src/persona_update.rs): nothing changes until he answers.
 */

/**
 * The rights he chose to look at in the editor: ticked there once, saved by him alone. `ticked`: those the offer
 * ticked and he has not touched since, `null` before the editor did it.
 */
export type Chosen = { tools: string[]; ticked: string[] | null }
const chosen = new Map<string, Chosen>()
/** Sent when he declines rights: `detail` names the persona and what the offer had ticked. */
export const OFFER_DECLINED = "assistant:offer-declined"
const readers = new Set<() => void>()
let version = 0
const touched = () => { version++; readers.forEach((r) => r()) }
export const useChosenRights = (persona: string) => {
  useSyncExternalStore((r) => { readers.add(r); return () => { readers.delete(r) } }, () => version, () => 0)
  return chosen.get(persona)
}
/** A second press only leads back to the editor: what the first one ticked is still known as the offer's. */
const choose = (persona: string, tools: string[]) => { if (!chosen.has(persona)) { chosen.set(persona, { tools, ticked: null }); touched() } }
/** Unticks in the editor what the offer had ticked and he left as it was. */
const untick = (persona: string, ticked: string[]) => { if (ticked.length > 0) window.dispatchEvent(new CustomEvent(OFFER_DECLINED, { detail: { persona, ticked } })) }
/** Before a save: whether some of what the offer ticked was declined in another page since, in which case it is unticked. */
export async function declinedElsewhere(persona: string, onUnauthorized: () => void): Promise<boolean> {
  const ticked = chosen.get(persona)?.ticked ?? []
  if (ticked.length === 0) return false
  const open = (await personaUpdates(onUnauthorized)).find((u) => u.persona === persona)?.rights.map((r) => r.tool) ?? []
  const gone = ticked.filter((tool) => !open.includes(tool))
  if (gone.length === 0) return false
  forgetChosen(persona)
  untick(persona, gone)
  return true
}
export const forgetChosen = (persona: string) => { if (chosen.delete(persona)) touched() }

const toThe = (persona: string) => (persona === "coordinator" ? "au Coordinateur" : `à ${nameOf(persona)}`)
const ofThe = (persona: string) => (persona === "coordinator" ? "du Coordinateur" : `de ${nameOf(persona)}`)

export function PersonaOffers({ persona, onUnauthorized }: { persona?: string; onUnauthorized: () => void }) {
  const [updates, setUpdates] = useState<PersonaUpdate[]>([])
  const [problem, setProblem] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const read = useCallback(async () => {
    // A browser that may not change definitions is offered nothing.
    try { setUpdates(await personaUpdates(onUnauthorized)) } catch { /* the page stands without the offer */ }
  }, [onUnauthorized])
  useEffect(() => {
    void read()
    const again = () => void read()
    window.addEventListener(DEFINITION_SAVED, again)
    return () => window.removeEventListener(DEFINITION_SAVED, again)
  }, [read])
  const answer = async (update: PersonaUpdate, body: { take: boolean; tools?: string[]; role?: string }) => {
    setBusy(true)
    setProblem(null)
    try {
      setUpdates(await answerPersonaUpdate(update.persona, { revision: update.revision, ...body }, onUnauthorized))
      if (body.tools) {
        const ticked = chosen.get(update.persona)?.ticked ?? []
        forgetChosen(update.persona)
        if (!body.take) untick(update.persona, ticked)
      }
      if (body.take) window.dispatchEvent(new CustomEvent(DEFINITION_SAVED, { detail: update.persona }))
    } catch (e) {
      // Only the server's own refusal says nothing was done; a lost answer says nothing either way.
      if (e instanceof HttpError && ![0, 502, 503, 504].includes(e.status)) {
        const why = e.reason === "definition_changed" ? "la proposition ou la définition a changé entre-temps" : e.message
        setProblem(`Rien n’a changé : ${why}. La proposition a été relue.`)
      } else {
        setProblem("Pas de réponse claire : vérifiez les droits et le rôle du persona avant de recommencer.")
        window.dispatchEvent(new CustomEvent(DEFINITION_SAVED, { detail: update.persona }))
      }
      await read()
    }
    setBusy(false)
  }
  const shown = updates.filter((u) => !persona || u.persona === persona)
  if (shown.length === 0 && !problem) return null
  return (
    <section aria-label="Nouveautés de Bosco" data-section="persona-offers" className="flex flex-col gap-3">
      {problem && <p role="alert" className="m-0 text-destructive [overflow-wrap:anywhere]">{problem}</p>}
      {shown.map((u) => (
        <div key={u.persona} className="flex flex-col gap-3">
          {u.rights.length > 0 && (
            <Callout tone="info">
              <p className="m-0 text-foreground">{`Bosco peut maintenant : ${u.rights.map((r) => r.words).join(" ; ")}. Donner ces droits ${toThe(u.persona)} ?`}</p>
              {u.maybe_removed && <p className="m-0 text-meta text-warn">Certains ont peut-être été retirés par vous.</p>}
              <div className="flex flex-wrap gap-2 pt-1">
                <Button disabled={busy} data-action="offer-give" onClick={() => void answer(u, { take: true, tools: u.rights.map((r) => r.tool) })}>Donner ces droits</Button>
                <Button variant="outline" disabled={busy} data-action="offer-choose" onClick={() => { choose(u.persona, u.rights.map((r) => r.tool)); location.hash = `#personas/${u.persona}/outils` }}>Choisir</Button>
                <Button variant="ghost" disabled={busy} data-action="offer-decline" onClick={() => void answer(u, { take: false, tools: u.rights.map((r) => r.tool) })}>Non merci</Button>
              </div>
            </Callout>
          )}
          {u.role && (
            <Callout tone="info">
              <p className="m-0 text-foreground">{u.role.edited
                ? `Une nouvelle version du rôle ${ofThe(u.persona)} existe. Vous avez modifié le vôtre : il n’est pas remplacé.`
                : `Le rôle ${ofThe(u.persona)} a une nouvelle version. Le vôtre est l’ancien, sans modification.`}</p>
              <Comparison current={u.role.current} proposed={u.role.proposed} />
              <div className="flex flex-wrap gap-2 pt-1">
                {!u.role.edited && <Button disabled={busy} data-action="offer-role" onClick={() => void answer(u, { take: true, role: u.role!.digest })}>Prendre le nouveau rôle</Button>}
                <Button variant="ghost" disabled={busy} data-action="offer-keep-role" onClick={() => void answer(u, { take: false, role: u.role!.digest })}>Garder le mien</Button>
              </div>
            </Callout>
          )}
        </div>
      ))}
    </section>
  )
}

const sentences = (text: string) => text.split(/(?<=[.!?»])\s+|\n+/).map((s) => s.trim()).filter(Boolean)

const count = (text: string, words: RegExp) => text.match(words)?.length ?? 0
const french = (text: string) => count(text, /\b(le|la|les|des|une|vous|et)\b/gi) > count(text, /\b(the|you|and|of|with|when)\b/gi)

/**
 * Both roles sentence by sentence; what the other one does not say is marked. When hardly a sentence is left, marking
 * everything says nothing: it is named a rewrite and both are shown plainly.
 */
function Comparison({ current, proposed }: { current: string; proposed: string }) {
  const [mine, theirs] = [sentences(current), sentences(proposed)]
  const shared = mine.filter((s) => theirs.includes(s)).length
  const rewritten = shared * 5 < Math.max(mine.length, theirs.length)
  const column = (title: string, text: string[], other: string[]) => (
    <div className="flex min-w-0 flex-[1_1_18rem] flex-col gap-1">
      <p className="m-0 font-medium text-foreground">{title}</p>
      <div className="max-h-72 overflow-auto rounded-lg border bg-card p-2.5 text-meta [overflow-wrap:anywhere]">
        {text.map((s, i) => rewritten || other.includes(s) ? <span key={i}>{s} </span> : <mark key={i} className="bg-primary/15 text-foreground">{s} </mark>)}
      </div>
    </div>
  )
  return (
    <>
      {rewritten && <p className="m-0 text-foreground">{french(proposed) && !french(current) ? "Réécrit en français" : "Entièrement réécrit"}</p>}
      <details>
        <summary className="cursor-pointer">Comparer</summary>
        <div className="flex flex-wrap gap-3 pt-2">{column("Le vôtre", mine, theirs)}{column("Le nouveau", theirs, mine)}</div>
      </details>
    </>
  )
}
