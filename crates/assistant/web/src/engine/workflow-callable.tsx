import { callableCheck, callableContract, type CallableContract } from "./api"
import type { CardReading } from "./definition"

/** What activating a callable contract does for the model, and what it does not grant. */
export const CALLABLE_LIMITS = "Activer enregistre ce contrat et les droits d’exécution des personas autorisés. Dès leur prochaine conversation, un persona épinglé reçoit ce workflow comme outil direct ; un autre persona autorisé le trouve à la demande avec workflow_search. Épingler ne donne aucun droit d’exécuter le workflow."

type PersonaChanges = { allowAdded: string[]; allowRemoved: string[]; pinAdded: string[]; pinRemoved: string[] }

function personaChanges(base: CallableContract | undefined, proposed: CallableContract | undefined): PersonaChanges {
  const before = { allow: base?.allow ?? [], pin: base?.pin ?? [] }
  const after = { allow: proposed?.allow ?? [], pin: proposed?.pin ?? [] }
  return {
    allowAdded: after.allow.filter((persona) => !before.allow.includes(persona)),
    allowRemoved: before.allow.filter((persona) => !after.allow.includes(persona)),
    pinAdded: after.pin.filter((persona) => !before.pin.includes(persona)),
    pinRemoved: before.pin.filter((persona) => !after.pin.includes(persona)),
  }
}

function changeParts(changes: PersonaChanges): string[] {
  const parts: string[] = []
  if (changes.allowAdded.length) parts.push(`ajoute l’exécution pour ${changes.allowAdded.join(", ")}`)
  if (changes.allowRemoved.length) parts.push(`retire l’exécution pour ${changes.allowRemoved.join(", ")}`)
  if (changes.pinAdded.length) parts.push(`épingle ${changes.pinAdded.join(", ")}`)
  if (changes.pinRemoved.length) parts.push(`désépingle ${changes.pinRemoved.join(", ")}`)
  return parts
}

/** The callable contract of a change card: the surface a persona would see, who may execute it,
 * who sees it pinned, and what changes against the active version. */
export function CallableRequest({ reading, part }: { reading: CardReading; part: "alert" | "detail" }) {
  const change = reading.card.change
  if (!change || change.target_kind !== "workflow") return null
  const proposed = callableContract(reading.proposed)
  const baseVersion = change.base_version !== undefined
  const base = baseVersion && change.base_definition ? callableContract(reading.base) : undefined
  const delta = change.rights_delta
  const executeInvolved = !!delta && [...delta.added, ...delta.removed].some((right) => right.startsWith("execute:"))
  if (proposed === undefined && base === undefined && !executeInvolved) return null
  const check = callableCheck(reading)
  if (check.kind === "mismatch" || proposed === null || base === null || (baseVersion && !change.base_definition)) {
    const why = check.kind === "mismatch" ? check.why : "la définition affichée est illisible"
    return part === "detail" ? null : (
      <p role="alert" data-callable-check="mismatch" className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">
        Contrat d’outil non vérifié : {why}. Cette page ne peut pas activer cette carte.
      </p>
    )
  }
  if (part === "alert") return null
  const removed = proposed === undefined
  const parts = changeParts(personaChanges(base, proposed))
  return (
    <section data-section="card-callable" aria-label="Outil appelable" className="flex flex-col gap-2 rounded-lg border bg-background p-3">
      <p className="m-0 font-medium">{removed ? "Outil appelable retiré" : "Outil appelable"}</p>
      {removed ? (
        <p data-callable-removed className="m-0">Cette version retire le contrat d’outil : plus aucun persona n’est autorisé à exécuter ce workflow par ce contrat.</p>
      ) : (
        <>
          <p data-callable-description className="m-0 [overflow-wrap:anywhere]">{proposed.description}</p>
          <dl className="m-0 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5 text-meta">
            <dt className="text-muted-foreground">Entrée</dt>
            <dd data-callable-input className="m-0 [overflow-wrap:anywhere]">
              {proposed.input.length ? proposed.input.map((field) => `${field.name} (${field.type}${field.optional ? ", facultatif" : ""})`).join(", ") : "aucune entrée"}
            </dd>
            <dt className="text-muted-foreground">Personas autorisés</dt>
            <dd data-callable-allow className="m-0 [overflow-wrap:anywhere]">{proposed.allow.join(", ")}</dd>
            <dt className="text-muted-foreground">Personas épinglés</dt>
            <dd data-callable-pin className="m-0 [overflow-wrap:anywhere]">{proposed.pin.length ? proposed.pin.join(", ") : "aucune"}</dd>
          </dl>
        </>
      )}
      {baseVersion && (
        <p data-callable-changes className="m-0 [overflow-wrap:anywhere]">
          Changements : {parts.length ? parts.join(" ; ") : "aucun changement des personas autorisés ou épinglés"}.
        </p>
      )}
      <p className="m-0 text-meta text-muted-foreground" data-callable-limits>{CALLABLE_LIMITS}</p>
    </section>
  )
}
