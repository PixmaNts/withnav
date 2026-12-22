import { ownerZone } from "./owner-zone"
import { useCallback, useEffect, useRef, useState } from "react"
import { ArrowClockwiseIcon, ArrowRightIcon, ClockCounterClockwiseIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Loading, Pill } from "../ui"
import { EngineError, getWorkflowVersions, proposeRollback, type WorkflowVersion } from "./api"

type Read = { status: "loading" } | { status: "ready"; items: WorkflowVersion[] } | { status: "missing" } | { status: "error"; error: string }
type Note = { bad: boolean; text: string; card?: boolean }

const CARD_STATE: Record<string, string> = {
  pending: "Proposition en attente de votre réponse", approved: "Approuvée", refused: "Refusée", expired: "Expirée sans réponse", withdrawn: "Retirée",
}
const CARD_TONE: Record<string, "ok" | "bad" | "warn" | "muted"> = { pending: "warn", approved: "ok", refused: "bad", expired: "muted", withdrawn: "muted" }

const describe = (e: unknown) => (e instanceof EngineError ? (e.code ?? e.message) : String(e))

const dateFr = (iso: string | undefined) => {
  if (!iso) return null
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString("fr-FR", { timeZone: ownerZone(), dateStyle: "medium", timeStyle: "short" })
}

/** What a refused or unclear proposal of a return means to the owner; nothing is ever sent again on its own. */
function refusal(e: unknown, version: number): string {
  if (!(e instanceof EngineError)) return `Retour à la version ${version} non proposé : ${describe(e)}. Rien n’a été enregistré.`
  if (e.unknown) return "Réponse perdue ou illisible : on ne sait pas si la proposition a été créée. Rien n’a été renvoyé ; relisez l’historique avant de réessayer."
  if (e.status === 409 && e.code === "already_active") return `La version ${version} est déjà la version active, ou a exactement son contenu : il n’y a rien à proposer.`
  if (e.status === 404 && e.code === "unknown_version") return `La version ${version} n’existe pas pour ce workflow.`
  if (e.status === 404) return "Ce workflow n’existe plus."
  if (e.status === 422) {
    const why = e.fields.map((f) => f.message).join(" ; ")
    return `La version ${version} n’est plus valide avec ce que l’assistant propose aujourd’hui${why ? ` (${why})` : ""}. Rien n’a été enregistré.`
  }
  if (e.status === 403) return "Action refusée : cette session n’a pas le droit de la faire. Rien n’a été enregistré."
  return `Retour à la version ${version} refusé (${e.code ?? e.status ?? "réseau"}). Rien n’a été enregistré.`
}

/**
 * A workflow's stored versions, newest first, and the way back to an earlier one. Returning to a version only proposes
 * its content again as a new version: the owner answers that card in Aujourd’hui, and nothing changes before.
 */
export function WorkflowVersions({ id, activeVersion, onSignedOut }: { id: string; activeVersion?: number; onSignedOut: () => void }) {
  const [read, setRead] = useState<Read>({ status: "loading" })
  const [note, setNote] = useState<Note | null>(null)
  const [busy, setBusy] = useState<number | null>(null)
  // One proposal at a time, taken synchronously: a second click never sends a second request.
  const sending = useRef(false)
  const sequence = useRef(0)
  const load = useCallback(async (quiet = false) => {
    const mine = ++sequence.current
    if (!quiet) setRead({ status: "loading" })
    try {
      const versions = await getWorkflowVersions(id)
      if (mine === sequence.current) setRead(versions ? { status: "ready", items: versions.items } : { status: "missing" })
    } catch (e) {
      if (mine !== sequence.current) return
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      setRead({ status: "error", error: describe(e) })
    }
  }, [id, onSignedOut])
  // Read again when the workflow's active version moved (an approval elsewhere).
  useEffect(() => {
    void load()
    return () => { sequence.current += 1 }
  }, [load, activeVersion])

  const rollBack = async (version: number) => {
    if (sending.current) return
    sending.current = true
    setBusy(version); setNote(null)
    try {
      const card = await proposeRollback(id, version)
      setNote({ bad: false, card: true, text: `Retour à la version ${version} proposé comme version ${card.change?.version ?? "suivante"} : rien n’est activé. Répondez à la carte dans Aujourd’hui pour l’approuver ou la refuser.` })
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      setNote({ bad: true, text: refusal(e, version) })
    } finally {
      sending.current = false
      setBusy(null)
      void load(true)
    }
  }

  return (
    <section aria-label={`Versions de ${id}`} data-section="workflow-versions" className="flex flex-col gap-2">
      <p className="m-0 text-meta text-muted-foreground">
        Toutes les versions restent enregistrées. Revenir à une version la propose de nouveau comme nouvelle version : vous la relisez et l’approuvez comme une modification, et les exécutions déjà parties gardent la leur.
      </p>
      <p role="status" data-versions-note={note ? (note.bad ? "refused" : "proposed") : undefined} className={note?.bad ? "m-0 text-meta text-destructive [overflow-wrap:anywhere]" : "m-0 text-meta [overflow-wrap:anywhere]"}>
        {note?.text}
        {note?.card && <> <a href="#aujourdhui" className="inline-flex items-center gap-1 text-info no-underline hover:underline">Ouvrir Aujourd’hui<ArrowRightIcon aria-hidden className="size-3" /></a></>}
      </p>
      {read.status === "loading" ? <Loading rows={2} label="Lecture des versions" />
        : read.status === "error" ? <div role="alert" className="flex flex-col items-start gap-2 text-destructive">
          <p className="m-0">Lecture des versions échouée : {read.error}.</p>
          <Button size="sm" variant="outline" onClick={() => void load()}><ArrowClockwiseIcon aria-hidden />Réessayer</Button>
        </div>
          : read.status === "missing" ? <p role="alert" className="m-0 text-muted-foreground">Le moteur n’a pas de workflow « {id} ».</p>
            : read.items.length === 0 ? <p className="m-0 rounded-xl border border-dashed px-4 py-3 text-muted-foreground">Aucune version enregistrée.</p>
              : <ol className="m-0 list-none divide-y overflow-hidden rounded-xl border bg-card p-0">
                {read.items.map((v) => (
                  <li key={v.version} data-version={v.version} data-active={v.active ? "true" : undefined} className="flex flex-col gap-1.5 px-3.5 py-2.5">
                    <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                      <span className="font-mono font-semibold">v{v.version}</span>
                      {v.active && <Pill tone="ok">Version active</Pill>}
                      {v.state && <Pill tone={CARD_TONE[v.state] ?? "muted"}>{CARD_STATE[v.state] ?? v.state}</Pill>}
                      <code className="font-mono text-meta text-muted-foreground" title={v.hash}>{v.hash.slice(0, 8)}</code>
                      {v.base_version !== undefined && <span className="text-meta text-muted-foreground">sur la v{v.base_version}</span>}
                      {v.created_at && <time dateTime={v.created_at} className="text-meta text-muted-foreground">{dateFr(v.created_at)}</time>}
                      {!v.active && <Button size="sm" variant="outline" className="ml-auto" data-rollback-version={v.version} disabled={busy !== null} onClick={() => void rollBack(v.version)}>
                        <ClockCounterClockwiseIcon aria-hidden />{busy === v.version ? "Proposition…" : "Revenir à cette version"}{" "}<span className="sr-only">(version {v.version})</span>
                      </Button>}
                    </div>
                    {v.sentence && <p className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">{v.sentence}</p>}
                  </li>
                ))}
              </ol>}
    </section>
  )
}
