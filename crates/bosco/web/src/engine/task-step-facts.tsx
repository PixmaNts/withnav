import type { ReactNode } from "react"
import { Facts } from "../ui"
import { type ObjectValue } from "./workflow-graph"
import { objectValue } from "../json"

/**
 * The task step facts the workflow inspector and the approval proposal both show: what a task creation asks for, what a
 * task lookup matches, and what a routed find does with each outcome.
 */

export const FIND_TASKS_ROUTES = "Continue par « aucune » si rien ne correspond, « une seule » si une seule tâche correspond, « plusieurs » sinon ; entre plusieurs tâches, il ne choisit jamais à votre place."

export function SettingJson({ value }: { value: unknown }) {
  return <pre className="m-0 whitespace-pre-wrap rounded-md border bg-card p-2 font-mono text-meta leading-relaxed [overflow-wrap:anywhere]">{JSON.stringify(value, null, 2)}</pre>
}

/** The criteria of a task lookup (`task.find` or `find_tasks`): literal fields and waiting keys, as code. */
export function FindFacts({ find }: { find: ObjectValue }) {
  const rows: [string, ReactNode][] = []
  for (const [key, label] of [["category", "Catégorie"], ["assignee", "Destinataire"], ["state", "État"]] as const) {
    const expression = find[key]
    if (typeof expression === "string") rows.push([label, <code className="font-mono">{expression}</code>])
  }
  const waiting = Object.entries(objectValue(find.waiting_for) ?? {}).filter((entry): entry is [string, string] => typeof entry[1] === "string")
  if (waiting.length > 0) {
    rows.push(["Attente", "En attente de"])
    for (const [key, expression] of waiting) rows.push([key, <code className="font-mono">{expression}</code>])
  }
  return <Facts rows={rows} />
}

export function CreationFacts({ creation }: { creation: ObjectValue }) {
  const waiting = Object.entries(objectValue(creation.waiting_for) ?? {}).filter((entry): entry is [string, string] => typeof entry[1] === "string")
  return <>
    <Facts rows={[
      ["Destinataire", creation.assignee === "owner" ? "Vous" : String(creation.assignee ?? "—")],
      ["Catégorie", String(creation.category ?? "—")],
      ["Titre", <code className="font-mono">{String(creation.title ?? "—")}</code>],
      ...(creation.start === "auto" ? [["Démarrage", "démarrage automatique demandé"] as [string, ReactNode]] : []),
      ...(creation.send_result === "telegram" ? [["Résultat", "résultat envoyé sur Telegram"] as [string, ReactNode]] : []),
      ...(waiting.length > 0
        ? [["Attente", "La tâche est créée en attente"] as [string, ReactNode],
          ...waiting.map(([key, expression]) => [key, <code key={key} className="font-mono">{expression}</code>] as [string, ReactNode])]
        : []),
    ]} />
    {Object.keys(objectValue(creation.data) ?? {}).length > 0 && <><p className="m-0 text-muted-foreground">Données de la tâche</p><SettingJson value={creation.data} /></>}
  </>
}
