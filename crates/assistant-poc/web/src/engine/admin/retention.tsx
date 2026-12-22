import { useCallback, useEffect, useState } from "react"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Loading, plural } from "../../ui"
import { EngineError } from "../api"
import { getRetention, resumeRetention, writeRetention, type AdminRetention } from "../admin-api"
import { Banner, FieldError, Group, type Notify } from "./parts"
import { dateLabel, describe, explain } from "./shared"
import { ownerZone } from "../owner-zone"

const MAX_DAYS = 3650
/** A date with its year and time: the owner compares it with a clock, and a wrong one is often wrong by a year. */
const clockFr = (iso: string) => new Date(iso).toLocaleString("fr-FR", { timeZone: ownerZone(), dateStyle: "long", timeStyle: "short" })
const Clock = ({ at }: { at: string }) => <time dateTime={at}>{clockFr(at)}</time>
const runs = (n: number) => plural(n, "exécution")

/**
 * How long the detail of finished runs is kept. It is saved apart from the other settings: it lives in the engine's
 * database under its own revision, and it applies at once. A duration that would erase runs right away is asked
 * about first, with their number, because what is erased cannot be brought back.
 */
export function RetentionSection({ onSignedOut, notify, onDirty }: { onSignedOut: () => void; notify: Notify; onDirty: (dirty: boolean) => void }) {
  const [retention, setRetention] = useState<AdminRetention | null>(null)
  const [readError, setReadError] = useState<string | null>(null)
  const [enabled, setEnabled] = useState(true)
  const [days, setDays] = useState("")
  const [problem, setProblem] = useState<string | null>(null)
  const [stale, setStale] = useState(false)
  const [busy, setBusy] = useState(false)
  const [asked, setAsked] = useState<number | null>(null)

  const show = useCallback((next: AdminRetention) => {
    setRetention(next)
    setEnabled(next.enabled)
    setDays(String(next.days))
    setProblem(null)
    setStale(false)
  }, [])
  const read = useCallback(async () => {
    setReadError(null)
    try {
      show(await getRetention())
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) onSignedOut()
      else setReadError(describe(error))
    }
  }, [onSignedOut, show])
  useEffect(() => { void read() }, [read])

  const dirty = retention !== null && (enabled !== retention.enabled || days !== String(retention.days))
  useEffect(() => { onDirty(dirty) }, [dirty, onDirty])
  useEffect(() => () => onDirty(false), [onDirty])

  const save = async (confirmed: number) => {
    if (!retention || busy) return
    const wanted = Number(days)
    if (!Number.isInteger(wanted) || wanted < 1 || wanted > MAX_DAYS) {
      setProblem(`Entrez un nombre entier de jours, de 1 à ${MAX_DAYS}.`)
      return
    }
    setBusy(true)
    notify(null)
    try {
      const outcome = await writeRetention(retention.revision, enabled, wanted, confirmed)
      if ("unconfirmed" in outcome) {
        setAsked(outcome.unconfirmed)
        return
      }
      setAsked(null)
      show(outcome.saved)
      notify({ tone: "ok", text: "Durée de conservation enregistrée." })
    } catch (error) {
      setAsked(null)
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      if (error instanceof EngineError && error.code === "settings_changed") setStale(true)
      notify({ tone: "bad", text: explain(error).text })
    } finally {
      setBusy(false)
    }
  }

  const resume = async (clockAt: string) => {
    if (busy) return
    setBusy(true)
    notify(null)
    try {
      const next = await resumeRetention(clockAt)
      // Only the purge changed: a duration being edited is kept.
      setRetention((current) => (current ? { ...current, suspended: next.suspended } : next))
      notify({ tone: "ok", text: "Date confirmée : l’effacement reprend." })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      if (error instanceof EngineError && error.code === "clock_moved") {
        notify({ tone: "bad", text: "La date de la machine a encore changé : rien n’a repris. Vérifiez la nouvelle date affichée." })
        try {
          const next = await getRetention()
          setRetention((current) => (current ? { ...current, suspended: next.suspended } : next))
        } catch (failure) {
          setReadError(describe(failure))
        }
      } else notify({ tone: "bad", text: explain(error).text })
    } finally {
      setBusy(false)
    }
  }

  const suspended = retention?.suspended ?? null
  return (
    <Group title="Conservation des exécutions" help="Combien de temps garder le détail de ce que vos workflows ont fait." data-section="retention">
      {readError !== null ? (
        <div className="flex flex-wrap items-center gap-2.5 px-4 py-3">
          <p role="alert" className="m-0 flex-1 text-destructive">Impossible de lire la durée de conservation : {readError}.</p>
          <Button size="sm" variant="outline" data-action="retention-reload" onClick={() => void read()}>Relire la conservation</Button>
        </div>
      ) : retention === null ? <div className="px-4 py-3"><Loading rows={1} label="Conservation" /></div> : (
        <div className="flex flex-col gap-3 px-4 py-3">
          {suspended && (
            <Banner tone="warn" title="Effacement suspendu : la date de la machine n’est pas sûre." data-section="retention-suspended"
              actions={<Button size="sm" variant="outline" disabled={busy} data-action="retention-resume" onClick={() => void resume(suspended.clock_at)}>La date est correcte, reprendre</Button>}>
              Date de la machine : <Clock at={suspended.clock_at} />. Dernière date sûre : <Clock at={suspended.trusted_at} />. Suspendu depuis
              le <Clock at={suspended.since} />, selon la machine. Rien n’est effacé. L’effacement reprendra seul après 24 heures de
              fonctionnement avec une date stable.
            </Banner>
          )}
          <div className="flex flex-wrap items-end gap-2.5">
            <label className="flex items-center gap-2 self-end pb-2 text-sm pointer-coarse:min-h-11">
              <input type="checkbox" data-setting="retention_enabled" checked={enabled} onChange={(event) => setEnabled(event.target.checked)} />
              Effacer le détail des exécutions terminées
            </label>
            <Field className="min-w-40 flex-none">
              <FieldLabel htmlFor="retention-days">Après combien de jours (1 à {MAX_DAYS})</FieldLabel>
              <Input id="retention-days" type="number" min={1} max={MAX_DAYS} data-setting="retention_days" value={days} disabled={!enabled}
                aria-invalid={problem ? true : undefined} aria-describedby={problem ? "retention-days-error" : undefined}
                onChange={(event: { target: { value: string } }) => { setProblem(null); setDays(event.target.value) }} />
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
              ? <>Dernier passage le <time dateTime={retention.last_purge.at}>{dateLabel(retention.last_purge.at)}</time> : {retention.last_purge.runs === 0 ? "rien à effacer" : `détail de ${runs(retention.last_purge.runs)} effacé`}.</>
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
              {asked === 1 ? "Cette exécution est terminée" : "Ces exécutions sont terminées"} depuis plus de {plural(Number(days), "jour")}. {asked === 1 ? "Son" : "Leur"} détail sera effacé {suspended ? "dès que l’effacement reprendra" : "dès maintenant"}, et vous ne pourrez pas le retrouver. La règle continue de s’appliquer : d’autres exécutions peuvent atteindre cette durée d’ici là, puis chaque jour.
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
