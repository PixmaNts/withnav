import { ownerZone } from "./owner-zone"
import { useState } from "react"
import { Button } from "@/components/ui/button"
import { EngineError, previewCard, type CardPreview, type EngineCard, type PreviewEvent } from "./api"

/** What the offline preview shows for a pending workflow modification; it never blocks approval. */

const dateTimeFr = (iso: string | undefined) => {
  if (!iso) return null
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString("fr-FR", { timeZone: ownerZone(), dateStyle: "medium", timeStyle: "short" })
}

/** A stable JSON spelling for comparing trigger definitions regardless of key order. */
const canonical = (value: unknown): string => {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`
  if (typeof value === "object" && value !== null) {
    const record = value as Record<string, unknown>
    return `{${Object.keys(record).sort().map((key) => `${JSON.stringify(key)}:${canonical(record[key])}`).join(",")}}`
  }
  return JSON.stringify(value) ?? "null"
}

function subscriptions(definition: string | undefined): unknown[] | null {
  if (!definition) return null
  try {
    const parsed: unknown = JSON.parse(definition)
    if (typeof parsed !== "object" || parsed === null || !Array.isArray((parsed as { subscribe?: unknown }).subscribe)) return null
    return (parsed as { subscribe: unknown[] }).subscribe
  } catch {
    return null
  }
}

/** Whether the candidate starts on a clock, or on another trigger than the active version: the preview replays actions only. */
export function previewsActionsOnly(card: EngineCard): boolean {
  const change = card.change
  if (!change) return false
  const proposed = subscriptions(change.definition)
  if (!proposed) return false
  const clock = proposed.some((entry) =>
    typeof entry === "object" && entry !== null && typeof (entry as { event?: unknown }).event === "string"
    && (entry as { event: string }).event.startsWith("clock."))
  if (clock) return true
  const base = subscriptions(change.base_definition)
  return base === null || canonical(proposed) !== canonical(base)
}

const PARTIAL_REASON_FR: Record<string, string> = {
  tool: "outil",
  model: "modèle",
  persona: "persona",
  transform: "transformation",
  would_wait: "attente programmée",
}

function outcomeFr(outcome: PreviewEvent["outcome"]): string {
  switch (outcome.state) {
    case "completed":
      return "se terminerait sur la version proposée"
    case "failed":
      return `échouerait${outcome.step ? ` à l'étape ${outcome.step}` : ""}${outcome.code ? ` (code ${outcome.code})` : ""}`
    case "would_ask":
      return `poserait la question : ${outcome.options.join(", ")} (étape ${outcome.step})`
    case "partial":
      return `s'arrêterait avant : ${PARTIAL_REASON_FR[outcome.reason] ?? "étape non prise en charge"} (non simulé) — étape ${outcome.step}`
  }
}

function outputValue(value: unknown): string {
  if (value === undefined) return "valeur indisponible"
  return JSON.stringify(value) ?? "null"
}

const PREVIEW_REFUSED: Record<string, string> = {
  input_unavailable: "données indisponibles : un événement retenu ne peut pas être rejoué.",
  card_changed: "la carte a changé depuis la dernière lecture : relisez-la avant de prévisualiser.",
  card_not_pending: "cette carte n’attend plus de réponse.",
  card_expired: "cette carte est expirée.",
  stale_base: "le workflow a changé depuis la proposition ; rien n’a été simulé.",
  change_invalid: "la version proposée n’est plus valide ; rien n’a été simulé.",
  not_modification: "cette carte ne modifie pas un workflow existant.",
  state_too_large: "l’état actuel est trop volumineux pour être simulé hors ligne.",
  preview_in_progress: "une autre prévisualisation est déjà en cours sur l’hôte.",
}

function previewErrorFr(error: unknown): string {
  if (error instanceof EngineError) {
    if (error.code && PREVIEW_REFUSED[error.code]) return PREVIEW_REFUSED[error.code]
    if (error.status === 401) return "session expirée : re-pairez le navigateur pour prévisualiser."
    return `prévisualisation indisponible (${error.code ?? error.message})`
  }
  return "prévisualisation indisponible"
}

function PreviewEventItem({ event }: { event: PreviewEvent }) {
  const effects = event.outputs.length + event.tasks.length + event.seen.length
  return (
    <li data-preview-event={event.admission_sequence} className="border-t pt-2 first:border-t-0 first:pt-0">
      <p className="m-0 text-meta text-muted-foreground">
        <time dateTime={event.occurred}>{dateTimeFr(event.occurred)}</time> · <code className="font-mono">{event.kind}</code>
      </p>
      <p className="m-0">{outcomeFr(event.outcome)}</p>
      {event.outputs.map((output) => (
        <p key={`output-${output.name}`} className="m-0 text-meta">
          écrirait <code className="font-mono">{output.name}</code> = <code className="font-mono [overflow-wrap:anywhere]">{outputValue(output.value)}</code>
        </p>
      ))}
      {event.tasks.map((task) => (
        <p key={`task-${task.id}`} className="m-0 text-meta">
          {task.action === "created" ? "créerait la tâche" : "mettrait à jour la tâche"}{" "}
          <code className="font-mono [overflow-wrap:anywhere]">{task.id}</code> (état <code className="font-mono">{task.state}</code>)
        </p>
      ))}
      {event.seen.map((seen, index) => (
        <p key={`seen-${seen.set}-${index}`} className="m-0 text-meta">
          {seen.mode === "add" ? "ajouterait la clé" : "vérifierait la clé"} dans « {seen.set} » : {seen.result ? "oui" : "non"}
        </p>
      ))}
      {effects === 0 && event.outcome.state === "completed" && <p className="m-0 text-meta text-muted-foreground">aucun effet</p>}
      {event.truncated && <p className="m-0 text-meta text-destructive">résultats tronqués</p>}
    </li>
  )
}

/** Previews a pending workflow modification offline; state is keyed on the card and its binding by its caller. */
export function WorkflowPreview({ card }: { card: EngineCard }) {
  const [shown, setShown] = useState<{ preview: CardPreview } | { error: string } | null>(null)
  const [busy, setBusy] = useState(false)
  const actionsOnly = previewsActionsOnly(card)
  const run = async () => {
    if (busy) return
    setBusy(true)
    try {
      setShown({ preview: await previewCard(card) })
    } catch (error) {
      setShown({ error: previewErrorFr(error) })
    } finally {
      setBusy(false)
    }
  }
  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap gap-2">
        <Button size="sm" variant="outline" data-action="card-preview" disabled={busy} onClick={() => void run()}>
          Prévisualiser sur les derniers événements
        </Button>
      </div>
      {shown && "preview" in shown ? (
        <section data-preview-panel aria-label="Prévisualisation hors ligne" className="flex flex-col gap-2 rounded-lg border bg-background p-3">
          <p className="m-0 font-medium">Simulé sur l'état du {dateTimeFr(shown.preview.snapshot_at)}</p>
          <p className="m-0 text-meta text-muted-foreground">
            Version {shown.preview.base_version} → {shown.preview.proposed_version} · rien n'est activé ni enregistré.
          </p>
          {actionsOnly && (
            <p data-preview-actions-only className="m-0 text-meta">
              Rejoue les événements passés pour tester les actions, pas le nouvel horaire / déclencheur
            </p>
          )}
          {shown.preview.events.length === 0 ? (
            <p className="m-0">Aucun événement passé pour ce déclencheur</p>
          ) : (
            <ol className="m-0 flex list-none flex-col gap-2 p-0">
              {shown.preview.events.map((event) => <PreviewEventItem key={event.admission_sequence} event={event} />)}
            </ol>
          )}
          {shown.preview.truncated && <p className="m-0 text-meta text-destructive">résultats tronqués</p>}
          {shown.preview.history_truncated && (
            <p className="m-0 text-meta text-muted-foreground">Seuls les événements les plus récents sont rejoués.</p>
          )}
        </section>
      ) : shown && "error" in shown ? (
        <p role="alert" data-preview-error className="m-0 text-meta text-destructive">{shown.error}</p>
      ) : null}
    </div>
  )
}
