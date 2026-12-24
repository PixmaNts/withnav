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

/** The rights he chose to look at in the editor: ticked there, saved by him alone. */
const chosen = new Map<string, string[]>()
const readers = new Set<() => void>()
let version = 0
const touched = () => { version++; readers.forEach((r) => r()) }
export const useChosenRights = (persona: string) => {
  useSyncExternalStore((r) => { readers.add(r); return () => { readers.delete(r) } }, () => version, () => 0)
  return chosen.get(persona)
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
      if (body.take) window.dispatchEvent(new CustomEvent(DEFINITION_SAVED, { detail: update.persona }))
    } catch (e) {
      const why = e instanceof HttpError && e.reason === "definition_changed" ? "la définition a changé entre-temps" : e instanceof Error ? e.message : String(e)
      setProblem(`Rien n’a changé : ${why}. La proposition a été relue, recommencez.`)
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
            <Callout tone="warn">
              <p className="m-0 text-foreground">{`Bosco peut maintenant : ${u.rights.map((r) => r.words).join(" ; ")}. Donner ces droits ${toThe(u.persona)} ?`}</p>
              {u.maybe_removed && <p className="m-0 text-meta text-muted-foreground">Certains ont peut-être été retirés par vous.</p>}
              <div className="flex flex-wrap gap-2 pt-1">
                <Button disabled={busy} data-action="offer-give" onClick={() => void answer(u, { take: true, tools: u.rights.map((r) => r.tool) })}>Donner ces droits</Button>
                <Button variant="outline" disabled={busy} data-action="offer-choose" onClick={() => { chosen.set(u.persona, u.rights.map((r) => r.tool)); touched(); location.hash = `#personas/${u.persona}/outils` }}>Choisir</Button>
                <Button variant="ghost" disabled={busy} data-action="offer-decline" onClick={() => void answer(u, { take: false, tools: u.rights.map((r) => r.tool) })}>Non merci</Button>
              </div>
            </Callout>
          )}
          {u.role && (
            <Callout tone="warn">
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

/** Both roles sentence by sentence; what the other one does not say is marked. */
function Comparison({ current, proposed }: { current: string; proposed: string }) {
  const column = (title: string, text: string, other: string) => {
    const there = new Set(sentences(other))
    return (
      <div className="flex min-w-0 flex-[1_1_18rem] flex-col gap-1">
        <p className="m-0 font-medium text-foreground">{title}</p>
        <div className="max-h-72 overflow-auto rounded-lg border bg-card p-2.5 text-meta [overflow-wrap:anywhere]">
          {sentences(text).map((s, i) => there.has(s) ? <span key={i}>{s} </span> : <mark key={i} className="bg-warn/20 text-foreground">{s} </mark>)}
        </div>
      </div>
    )
  }
  return (
    <details>
      <summary className="cursor-pointer">Comparer</summary>
      <div className="flex flex-wrap gap-3 pt-2">{column("Le vôtre", current, proposed)}{column("Le nouveau", proposed, current)}</div>
    </details>
  )
}
