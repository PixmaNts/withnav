import { useCallback, useEffect, useState } from "react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Loading } from "../../ui"
import { EngineError } from "../api"
import {
  createBackup, deleteBackup, listBackups, writeAutomaticBackups,
  type AdminBackups, type AutomaticBackups, type AutomaticBackupsWrite, type NotIncluded,
} from "../admin-api"
import { FieldError, FoldSummary, Group } from "./parts"
import { describe, explain } from "./shared"
import { megabytesFr } from "../sizes"
import { momentFr } from "../owner-zone"

const REFUSED: Record<string, string> = {
  backup_running: "Une sauvegarde est déjà en cours : attendez qu’elle se termine.",
  insufficient_space: "Espace disque insuffisant : libérez de la place ou supprimez une ancienne sauvegarde.",
  backup_location: "Le dossier des sauvegardes se trouve dans un dossier sauvegardé, ou c’est un lien : corrigez les dossiers de Bosco.",
}

const sizeLabel = (bytes: number) => bytes >= 1e9
  ? `${(bytes / 1e9).toLocaleString("fr-FR", { maximumFractionDigits: 1 })} Go`
  : megabytesFr(bytes)

const WHY: Record<string, string> = {
  persona_root: "dossier de persona placé ailleurs",
  link: "lien",
  definition: "définition illisible, son dossier est inconnu",
}

/** What a backup leaves out, one line per path. */
function LeftOut({ entries, when }: { entries: NotIncluded[]; when: "next" | "made" }) {
  if (entries.length === 0) return null
  return (
    <ul data-not-included={when} className="m-0 flex max-h-40 list-none flex-col gap-1 overflow-y-auto p-0 text-meta">
      {entries.map((entry) => (
        <li key={`${entry.kind}:${entry.path}`} className="[overflow-wrap:anywhere]">
          Non inclus : <code className="font-mono">{entry.path}</code> ({WHY[entry.kind] ?? entry.kind})
        </li>
      ))}
    </ul>
  )
}

/** Why a nightly backup failed, by the reason the host gives. */
export const BACKUP_FAILED: Record<string, string> = {
  insufficient_space: "espace disque insuffisant",
  backup_location: "le dossier des sauvegardes est un lien, ou se trouve dans un dossier sauvegardé",
  interrupted: "Bosco s’est arrêté pendant l’écriture",
}
const MAX_KEEP = 30

/** The nightly backups: what the last ones came to, and their three settings, followed without a restart. */
function AutomaticSection({ state, onSignedOut, onDirty, onSaved }: {
  state: AutomaticBackups
  onSignedOut: () => void
  onDirty: (dirty: boolean) => void
  /** The settings changed, or must be read again. */
  onSaved: () => Promise<void>
}) {
  // An edit keeps the revision it was made on, so another change meanwhile is refused, never overwritten.
  const [draft, setDraft] = useState<(Omit<AutomaticBackupsWrite, "keep"> & { keep: string }) | null>(null)
  const [busy, setBusy] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)
  const [stale, setStale] = useState(false)
  const [done, setDone] = useState(false)

  const read = { revision: state.revision, enabled: state.enabled, at: state.at, keep: String(state.keep) }
  const shown = draft ?? read
  const dirty = shown.enabled !== read.enabled || shown.at !== read.at || shown.keep !== read.keep
  useEffect(() => { onDirty(dirty) }, [dirty, onDirty])
  useEffect(() => () => onDirty(false), [onDirty])

  const edit = (change: Partial<typeof read>) => {
    setDraft({ ...shown, ...change })
    setProblem(null)
    setDone(false)
  }
  const reload = async () => {
    await onSaved()
    setDraft(null)
    setStale(false)
    setProblem(null)
  }
  const save = async () => {
    const keep = Number(shown.keep)
    if (!Number.isInteger(keep) || keep < 1 || keep > MAX_KEEP) return setProblem(`Entrez un nombre entier, de 1 à ${MAX_KEEP}.`)
    if (!shown.at) return setProblem("Entrez une heure.")
    setBusy(true)
    try {
      await writeAutomaticBackups({ ...shown, keep })
      await reload()
      setDone(true)
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) onSignedOut()
      else if (error instanceof EngineError && error.code === "settings_changed") setStale(true)
      else setProblem(explain(error).text)
    } finally {
      setBusy(false)
    }
  }

  return (
    <div data-section="automatic-backups" className="flex flex-col gap-3 rounded-lg border p-3">
      <ul className="m-0 flex list-none flex-col gap-1 p-0 text-sm">
        <li>{state.last_success ? `Dernière réussie : ${momentFr(state.last_success)}.` : "Aucune n’a encore réussi."}</li>
        <li>{state.next ? `Prochaine : ${momentFr(state.next)}.` : "Désactivées : aucune n’est prévue."}</li>
        {state.running && <li>Une sauvegarde automatique est en cours d’écriture.</li>}
        {state.last_failure && (
          <li className="text-warn">Dernier échec : {momentFr(state.last_failure.at)}, {BACKUP_FAILED[state.last_failure.reason] ?? `erreur pendant la copie (${state.last_failure.message})`}.</li>
        )}
      </ul>
      <label className="flex items-center gap-2 text-sm pointer-coarse:min-h-11">
        <input type="checkbox" checked={shown.enabled} disabled={busy} onChange={(event) => edit({ enabled: event.target.checked })} />
        Sauvegarder automatiquement chaque nuit
      </label>
      <div className="flex flex-wrap items-end gap-2.5">
        <Field className="min-w-32 flex-none">
          <FieldLabel htmlFor="backups-at">Heure</FieldLabel>
          <Input id="backups-at" type="time" value={shown.at} disabled={busy || !shown.enabled}
            onChange={(event: { target: { value: string } }) => edit({ at: event.target.value })} />
        </Field>
        <Field className="min-w-40 flex-none">
          <FieldLabel htmlFor="backups-keep">Nombre gardé (1 à {MAX_KEEP})</FieldLabel>
          <Input id="backups-keep" type="number" min={1} max={MAX_KEEP} value={shown.keep} disabled={busy || !shown.enabled}
            aria-invalid={problem ? true : undefined} aria-describedby={problem ? "backups-error" : undefined}
            onChange={(event: { target: { value: string } }) => edit({ keep: event.target.value })} />
        </Field>
        {dirty && !stale && (
          <div className="flex flex-wrap gap-2">
            <Button size="sm" disabled={busy} onClick={() => void save()}>Enregistrer ce réglage</Button>
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => { setDraft(null); setProblem(null) }}>Annuler ce changement</Button>
          </div>
        )}
      </div>
      {problem && <FieldError id="backups-error">{problem}</FieldError>}
      {stale && (
        <div className="flex flex-wrap items-center gap-2.5">
          <p role="alert" className="m-0 flex-1 text-warn">Les réglages ont changé ailleurs : relisez-les avant d’enregistrer.</p>
          <Button size="sm" variant="outline" onClick={() => void reload()}>Relire ce réglage</Button>
        </div>
      )}
      {done && <p role="status" className="m-0 text-sm">Réglage enregistré, appliqué sans redémarrage.</p>}
      <p className="m-0 text-meta text-muted-foreground">
        L’heure est celle de votre fuseau. Si Bosco était éteint à l’heure prévue, la sauvegarde se fait environ une minute après son retour, une seule par date. Une
        nouvelle sauvegarde réussie efface les automatiques les plus anciennes, jamais celles que vous avez faites.
      </p>
    </div>
  )
}

/**
 * Backups written beside the assistant's data by the same code as `bosco backup`. The page
 * lists and deletes them and gives the restore command; no archive goes through the browser.
 */
export function BackupList({ onSignedOut, onDirty, onSaved }: {
  onSignedOut: () => void
  onDirty: (dirty: boolean) => void
  /** `bosco.json` changed: what shares its revision has to be read again. */
  onSaved: () => void
}) {
  const [state, setState] = useState<AdminBackups | null>(null)
  const [busy, setBusy] = useState(false)
  const [asked, setAsked] = useState<string | null>(null)
  const [note, setNote] = useState<{ bad: boolean; text: string } | null>(null)

  const failed = useCallback((error: unknown, prefix: string) => {
    if (error instanceof EngineError && error.status === 401) onSignedOut()
    else setNote({ bad: true, text: REFUSED[error instanceof EngineError ? error.code ?? "" : ""] ?? `${prefix} : ${describe(error)}` })
  }, [onSignedOut])

  const read = useCallback(async () => {
    try {
      setState(await listBackups())
    } catch (error) {
      failed(error, "Lecture impossible")
    }
  }, [failed])

  useEffect(() => { void read() }, [read])

  const run = async (action: () => Promise<void>, done: string, lost: string) => {
    setBusy(true)
    setNote(null)
    try {
      await action()
      setNote({ bad: false, text: done })
    } catch (error) {
      if (error instanceof EngineError && error.unknown) setNote({ bad: true, text: lost })
      else failed(error, "Rien n’a été fait")
    }
    setAsked(null)
    await read()
    setBusy(false)
  }

  return (
    <Group title="Sauvegarde" help="Écrite à côté des données pendant que Bosco fonctionne." data-section="admin-backups">
      <div className="flex flex-col gap-3 px-4 py-3">
        {!state && !note && <Loading rows={2} label="Sauvegardes" />}
        {note && <p role={note.bad ? "alert" : "status"} className={note.bad ? "m-0 text-destructive" : "m-0"}>{note.text}</p>}
        {state && (
          <>
            {state.automatic
              ? <AutomaticSection state={state.automatic} onSignedOut={onSignedOut} onDirty={onDirty} onSaved={async () => { await read(); onSaved() }} />
              : <p className="m-0 text-warn">Les réglages des sauvegardes automatiques sont illisibles : corrigez config/bosco.json. Aucune ne se fait en attendant.</p>}
            <p className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">Dossier : {state.directory}</p>
            {state.backups.length > 0 && (
              <p className="m-0 text-meta text-muted-foreground">Espace utilisé : {sizeLabel(state.backups.reduce((sum, backup) => sum + backup.size_bytes, 0))}</p>
            )}
            <p className="m-0 text-warn">
              Ces sauvegardes sont sur le même disque que Bosco : elles ne protègent pas contre la perte de ce disque.{" "}
              <span className="[overflow-wrap:anywhere]">Recopiez ailleurs le dossier {state.directory}, par vos propres moyens.</span>
            </p>
            <LeftOut entries={state.not_included} when="next" />
            <div>
              <Button size="sm" disabled={busy} onClick={() => void run(createBackup, "Sauvegarde écrite.",
                "Issue inconnue : la réponse s’est perdue, la sauvegarde est peut-être encore en cours ou déjà écrite. La liste vient d’être relue ; rechargez la page dans un moment.")}>
                {busy ? "En cours…" : "Sauvegarder maintenant"}
              </Button>
            </div>
            <p className="m-0 text-meta text-muted-foreground">Une sauvegarde contient les clés des fournisseurs en clair, jamais la clé du coffre : gardez-la comme un secret.</p>
            <details data-section="backup-contents">
              <FoldSummary>Ce qu’une sauvegarde contient</FoldSummary>
              <div className="mt-2 flex flex-col gap-2">
                <p className="m-0 text-sm">
                  Contient la configuration, les conversations, les tâches, les workflows, les dossiers des personas et les clés des
                  fournisseurs en clair (auth.json) : elle est aussi privée que le dossier de Bosco. Ne contient pas la clé du coffre
                  {state.vault_key_file && <> (<code className="font-mono [overflow-wrap:anywhere]">{state.vault_key_file}</code>)</>}
                  {state.vault_key_credential && <> (identifiant systemd « {state.vault_key_credential} »)</>}, sans laquelle
                  les secrets du coffre sont illisibles : conservez-la à part. Les identifiants fournis par systemd ou par des variables
                  d’environnement n’y sont pas non plus.
                </p>
                <p className="m-0 text-meta text-muted-foreground">
                  Chaque base de données est copiée dans un état cohérent ; l’ensemble n’est pas un instantané unique. Les dossiers de personas
                  placés ailleurs et les liens ne sont pas copiés : ils sont nommés ici. Rien ne se télécharge depuis cette page.
                </p>
              </div>
            </details>
            {state.backups.length === 0 && <p className="m-0 text-meta">Aucune sauvegarde pour le moment.</p>}
            <ul className="m-0 flex list-none flex-col gap-2 p-0">
              {state.backups.map((backup) => (
                <li key={backup.name} data-backup={backup.name} className="flex flex-col gap-2 rounded-lg border p-3">
                  <p className="m-0 [overflow-wrap:anywhere]">
                    {backup.created_at ? momentFr(backup.created_at) : "Date inconnue"}, {sizeLabel(backup.size_bytes)}
                    {backup.automatic && ", automatique"}
                    {!backup.complete && " : incomplète, ne peut pas être restaurée"}
                    <span className="block font-mono text-meta text-muted-foreground">{backup.name}</span>
                  </p>
                  <LeftOut entries={backup.not_included} when="made" />
                  {backup.complete && (
                    <details>
                      <FoldSummary>Restaurer</FoldSummary>
                      <p className="m-0 mt-2 text-meta text-muted-foreground">
                        Dans un terminal, vers un dossier neuf (la restauration refuse un dossier non vide) :
                      </p>
                      <pre className="m-0 mt-1 overflow-x-auto rounded-lg bg-muted p-3 font-mono text-meta">{backup.restore_command}</pre>
                      <p className="m-0 mt-2 text-meta text-muted-foreground">
                        Au premier démarrage, les exécutions non terminées sont arrêtées et rien n’est renvoyé. Les horaires et les missions
                        passés depuis la sauvegarde ne sont pas rattrapés. Les tâches automatiques attendent votre accord. Un incident dans
                        Travail en donne la liste.
                      </p>
                    </details>
                  )}
                  <div className="flex flex-wrap items-center gap-2">
                    {asked === backup.name ? (
                      <>
                        <span className="text-meta">Cette copie sera effacée pour de bon.</span>
                        <Button size="sm" disabled={busy} onClick={() => void run(() => deleteBackup(backup.name), "Sauvegarde supprimée.",
                          "Issue inconnue : la réponse s’est perdue, la suppression a peut-être eu lieu. La liste vient d’être relue.")}>
                          Supprimer définitivement
                        </Button>
                        <Button size="sm" variant="ghost" onClick={() => setAsked(null)}>Garder</Button>
                      </>
                    ) : <Button size="sm" variant="outline" disabled={busy} onClick={() => setAsked(backup.name)}>Supprimer</Button>}
                  </div>
                </li>
              ))}
            </ul>
          </>
        )}
      </div>
    </Group>
  )
}
