import { useCallback, useEffect, useState } from "react"
import { Button } from "@/components/ui/button"
import { Loading } from "../../ui"
import { EngineError } from "../api"
import { createBackup, deleteBackup, listBackups, type AdminBackups, type NotIncluded } from "../admin-api"
import { FoldSummary, Group } from "./parts"
import { dateLabel, describe } from "./shared"

const REFUSED: Record<string, string> = {
  backup_running: "Une sauvegarde est déjà en cours : attendez qu’elle se termine.",
  insufficient_space: "Espace disque insuffisant : libérez de la place ou supprimez une ancienne sauvegarde.",
  backup_location: "Le dossier des sauvegardes se trouve dans un dossier sauvegardé, ou c’est un lien : corrigez les dossiers de l’assistant.",
}

const sizeLabel = (bytes: number) => bytes >= 1e9
  ? `${(bytes / 1e9).toLocaleString("fr-FR", { maximumFractionDigits: 1 })} Go`
  : `${(bytes / 1e6).toLocaleString("fr-FR", { maximumFractionDigits: 1 })} Mo`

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

/**
 * Backups written beside the assistant's data by the same code as `assistant backup`. The page
 * lists and deletes them and gives the restore command; no archive goes through the browser.
 */
export function BackupList({ onSignedOut }: { onSignedOut: () => void }) {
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
    <Group title="Sauvegarde" help="Écrite à côté des données pendant que l’assistant fonctionne." data-section="admin-backups">
      <div className="flex flex-col gap-3 px-4 py-3">
        <p className="m-0 text-sm">
          Contient la configuration, les conversations, les tâches, les workflows, la mémoire, les dossiers des personas et les clés des
          fournisseurs enregistrées : gardez-la comme un secret. Ne contient pas la clé du coffre
          {state?.vault_key_file && <> (<code className="font-mono [overflow-wrap:anywhere]">{state.vault_key_file}</code>)</>}
          {state?.vault_key_credential && <> (identifiant systemd « {state.vault_key_credential} »)</>}, sans laquelle
          les secrets du coffre sont illisibles : conservez-la à part. Les identifiants fournis par systemd ou par des variables
          d’environnement n’y sont pas non plus.
        </p>
        <p className="m-0 text-meta text-muted-foreground">
          Chaque base de données est copiée dans un état cohérent ; l’ensemble n’est pas un instantané unique. Les dossiers de personas
          placés ailleurs et les liens ne sont pas copiés : ils sont nommés ici.
        </p>
        <p className="m-0 text-meta text-muted-foreground">
          Un disque perdu emporte aussi ces copies : recopiez-les ailleurs. Elles ne se téléchargent pas depuis cette page.
        </p>
        {!state && !note && <Loading rows={2} label="Sauvegardes" />}
        {note && <p role={note.bad ? "alert" : "status"} className={note.bad ? "m-0 text-destructive" : "m-0"}>{note.text}</p>}
        {state && (
          <>
            <p className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">Dossier : {state.directory}</p>
            <LeftOut entries={state.not_included} when="next" />
            <div>
              <Button size="sm" disabled={busy} onClick={() => void run(createBackup, "Sauvegarde écrite.",
                "Issue inconnue : la réponse s’est perdue, la sauvegarde est peut-être encore en cours ou déjà écrite. La liste vient d’être relue ; rechargez la page dans un moment.")}>
                {busy ? "En cours…" : "Sauvegarder maintenant"}
              </Button>
            </div>
            {state.backups.length === 0 && <p className="m-0 text-meta">Aucune sauvegarde faite depuis cette page.</p>}
            <ul className="m-0 flex list-none flex-col gap-2 p-0">
              {state.backups.map((backup) => (
                <li key={backup.name} data-backup={backup.name} className="flex flex-col gap-2 rounded-lg border p-3">
                  <p className="m-0 [overflow-wrap:anywhere]">
                    {backup.created_at ? dateLabel(backup.created_at) : "Date inconnue"}, {sizeLabel(backup.size_bytes)}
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
