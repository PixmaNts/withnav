import { useCallback, useState } from "react"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Loading, plural } from "../../ui"
import { getRetention, writeRetention, type AdminRetention } from "../admin-api"
import { FieldError, Group, useSetting, type Notify } from "./parts"
import { explain } from "./shared"
import { momentFr } from "../owner-zone"

const MAX_DAYS = 3650
const runs = (n: number) => plural(n, "exécution")

const draftOf = (state: AdminRetention) => ({ enabled: state.enabled, days: String(state.days) })

/**
 * How long the detail of finished runs is kept. It is saved apart from the other settings: it lives in the engine's
 * database under its own revision, and it applies at once. A duration that would erase runs right away is asked
 * about first, with their number, because what is erased cannot be brought back.
 */
export function RetentionSection({ notify, onDirty }: { notify: Notify; onDirty: (dirty: boolean) => void }) {
  const [problem, setProblem] = useState<string | null>(null)
  const [asked, setAsked] = useState<number | null>(null)
  const adopted = useCallback(() => setProblem(null), [])
  const { state: retention, draft, setDraft, show, read, readError, conflict: stale, busy, dirty, write } = useSetting(getRetention, draftOf, onDirty, adopted)
  const { enabled, days } = draft ?? { enabled: true, days: "" }
  const edit = (patch: Partial<typeof draft>) => setDraft((current) => current && { ...current, ...patch })

  const save = async (confirmed: number) => {
    if (!retention || busy) return
    const wanted = Number(days)
    if (!Number.isInteger(wanted) || wanted < 1 || wanted > MAX_DAYS) {
      setProblem(`Entrez un nombre entier de jours, de 1 à ${MAX_DAYS}.`)
      return
    }
    notify(null)
    await write(async () => {
      const outcome = await writeRetention(retention.revision, enabled, wanted, confirmed)
      if ("unconfirmed" in outcome) {
        setAsked(outcome.unconfirmed)
        return
      }
      setAsked(null)
      show(outcome.saved)
      notify({ tone: "ok", text: "Durée de conservation enregistrée." })
    }, (error) => {
      setAsked(null)
      notify({ tone: "bad", text: explain(error).text })
    })
  }

  return (
    <Group title="Conservation des exécutions" help="Combien de temps garder le détail de ce que vos workflows ont fait." data-section="retention">
      {readError !== null ? (
        <div className="flex flex-wrap items-center gap-2.5 px-4 py-3">
          <p role="alert" className="m-0 flex-1 text-destructive">Impossible de lire la durée de conservation : {readError}.</p>
          <Button size="sm" variant="outline" data-action="retention-reload" onClick={() => void read()}>Relire la conservation</Button>
        </div>
      ) : retention === null ? <div className="px-4 py-3"><Loading rows={1} label="Conservation" /></div> : (
        <div className="flex flex-col gap-3 px-4 py-3">
          <div className="flex flex-wrap items-end gap-2.5">
            <label className="flex items-center gap-2 self-end pb-2 text-sm pointer-coarse:min-h-11">
              <input type="checkbox" data-setting="retention_enabled" checked={enabled} onChange={(event) => edit({ enabled: event.target.checked })} />
              Effacer le détail des exécutions terminées
            </label>
            <Field className="min-w-40 flex-none">
              <FieldLabel htmlFor="retention-days">Après combien de jours (1 à {MAX_DAYS})</FieldLabel>
              <Input id="retention-days" type="number" min={1} max={MAX_DAYS} data-setting="retention_days" value={days} disabled={!enabled}
                aria-invalid={problem ? true : undefined} aria-describedby={problem ? "retention-days-error" : undefined}
                onChange={(event: { target: { value: string } }) => { setProblem(null); edit({ days: event.target.value }) }} />
              {problem && <FieldError id="retention-days-error">{problem}</FieldError>}
            </Field>
          </div>
          <div className="flex flex-col gap-1.5 text-meta">
            <p className="m-0"><b className="font-medium">Effacé définitivement :</b> le contenu des événements reçus, les données et les résultats des étapes, les réponses des outils et des modèles.</p>
            <p className="m-0"><b className="font-medium">Gardé :</b> la ligne de l’exécution dans la liste (workflow, version, déclencheur, dates, état, étapes, jetons), ses sorties déclarées, les questions qu’elle vous a posées et vos réponses, et ce qui empêche de traiter deux fois un événement ou de refaire un envoi. Vos conversations, vos tâches et vos workflows ne sont pas touchés.</p>
            <p className="m-0">Jamais effacé tant qu’il sert : une exécution en cours ou en attente, ou liée à une tâche encore ouverte. Une exécution dont un envoi a une issue inconnue n’est effacée qu’une fois son incident clos.</p>
            <p className="m-0">Un événement reçu par plusieurs exécutions garde son contenu jusqu’à l’effacement de la dernière. Un événement qui n’a lancé aucune exécution garde le sien.</p>
            <p className="m-0">Les sauvegardes déjà faites gardent leur contenu.</p>
          </div>
          <p className="m-0 text-meta text-muted-foreground" data-retention-last>
            {retention.last_purge
              ? <>Dernier passage le <time dateTime={retention.last_purge.at}>{momentFr(retention.last_purge.at)}</time> : {retention.last_purge.runs === 0 ? "rien à effacer" : `détail de ${runs(retention.last_purge.runs)} effacé`}.</>
              : "Aucun passage terminé pour le moment."}
            {retention.erased_runs > 0 && ` ${runs(retention.erased_runs)} au total sans détail.`}
          </p>
          {stale && (
            <div className="flex flex-wrap items-center gap-2.5">
              <p role="alert" className="m-0 flex-1 text-warn">La durée de conservation a changé ailleurs : relisez-la avant d’enregistrer.</p>
              <Button size="sm" variant="outline" data-action="retention-reload" onClick={() => void read()}>Relire la conservation</Button>
            </div>
          )}
          {dirty && !stale && (
            <div className="flex flex-wrap justify-end gap-2">
              <Button size="sm" variant="ghost" disabled={busy} data-action="retention-discard" onClick={() => show(retention)}>Annuler ce changement</Button>
              <Button size="sm" disabled={busy} data-action="retention-save" onClick={() => void save(0)}>Appliquer cette durée</Button>
            </div>
          )}
        </div>
      )}
      <Dialog open={asked !== null} onOpenChange={(open) => { if (!open && !busy) setAsked(null) }}>
        <DialogContent className="w-[calc(100vw-1.5rem)] max-w-lg" data-section="retention-confirm">
          <DialogHeader>
            <DialogTitle>Effacer le détail d’au moins {runs(asked ?? 0)} ?</DialogTitle>
            <DialogDescription>
              {asked === 1 ? "Cette exécution est terminée" : "Ces exécutions sont terminées"} depuis plus de {plural(Number(days), "jour")}. {asked === 1 ? "Son" : "Leur"} détail sera effacé dès maintenant, et vous ne pourrez pas le retrouver. La règle continue de s’appliquer : d’autres exécutions peuvent atteindre cette durée d’ici là, puis chaque jour.
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="ghost" disabled={busy} onClick={() => setAsked(null)}>Ne rien effacer</Button>
            <Button variant="destructive" disabled={busy} data-action="retention-confirm" onClick={() => void save(asked ?? 0)}>Effacer {asked === 1 ? "ce détail" : "ces détails"}</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Group>
  )
}
