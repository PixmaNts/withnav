import { ArrowCounterClockwiseIcon, FlowArrowIcon, ChatsCircleIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import type { TraceEntry } from "../api"
import { go, Page } from "../app"
import { useStore } from "../store"
import { ManualEvent } from "./manual-event"
import { Callout, H1, H2, Pill, StatusLine, WorkflowSteps, kindLabel, plural, pretty, toolLabel } from "../ui"

export function Workflows() {
  const { app, replay, runReplay, approvedHere } = useStore()
  if (!app) return null
  const none = app.workflows.length === 0
  return (
    <Page>
      <H1 sub="Les règles approuvées, une par type d’événement. Leurs outils sont simulés." more={<>
        <p>En approuver une nouvelle remplace celle du même type.</p>
        <p>Vous pouvez les rejouer sur les mails lus, ou tester un événement écrit à la main.</p>
      </>}>Workflows</H1>

      <section aria-labelledby="w-replay" className="flex flex-col gap-3 rounded-xl border bg-card p-4">
        <h2 id="w-replay" className="m-0 font-heading text-lead font-semibold tracking-tight">Rejouer sur les mails déjà lus</h2>
        <p className="m-0 text-muted-foreground">
          Le serveur rejoue <strong className="text-foreground">uniquement le workflow approuvé le plus récemment</strong>{approvedHere ? ` (dans cet onglet : « ${approvedHere.name} »)` : ""}, sur tous les mails enregistrés, de toutes les lectures.
          Les mails déjà traités par cette version de la règle sont ignorés. Rien n’est lancé sans votre clic.
        </p>
        <div className="flex flex-wrap items-center gap-3">
          <Button onClick={() => void runReplay()} disabled={replay.busy || none}><ArrowCounterClockwiseIcon aria-hidden />{replay.busy ? "Rejeu en cours…" : "Rejouer le dernier approuvé"}</Button>
          {none && <span className="text-meta text-muted-foreground">Aucun workflow approuvé pour l’instant.</span>}
          {!none && app.mails.length === 0 && <span className="text-meta text-muted-foreground">Aucun mail lu : le rejeu n’aura rien à traiter.</span>}
        </div>
        <StatusLine note={replay.note} />
      </section>

      <section aria-labelledby="w-active" className="flex flex-col gap-3">
        <H2 id="w-active" count={app.workflows.length}>Actifs</H2>
        {none ? (
          <Empty className="border">
            <EmptyHeader>
              <EmptyMedia variant="icon"><FlowArrowIcon /></EmptyMedia>
              <EmptyTitle>Aucun workflow actif</EmptyTitle>
              <EmptyDescription>Rien ne s’exécute avant votre première approbation. Décrivez une règle dans la conversation ; vous lirez la règle exacte avant de l’approuver.</EmptyDescription>
            </EmptyHeader>
            <Button onClick={() => go("conversation")}><ChatsCircleIcon aria-hidden />Demander une règle</Button>
          </Empty>
        ) : (
          <ul className="m-0 flex list-none flex-col gap-3 p-0">
            {app.workflows.map((w, i) => (
              <li key={`${w.kind}-${i}`}>
                <article aria-labelledby={`wf-${i}`} className="flex flex-col gap-3 rounded-xl border bg-card p-4">
                  <div className="flex flex-wrap items-center gap-2">
                    <h3 id={`wf-${i}`} className="m-0 min-w-0 flex-1 text-lead font-semibold [overflow-wrap:anywhere]">{String(w.name)}</h3>
                    <Pill tone="ok">Actif</Pill>
                    <Pill>{kindLabel(String(w.kind))}</Pill>
                  </div>
                  <WorkflowSteps workflow={w} />
                </article>
              </li>
            ))}
          </ul>
        )}
      </section>

      <ManualEvent />

      <section aria-labelledby="w-trace" className="flex flex-col gap-3">
        <H2 id="w-trace" count={app.trace.length} aside="la toute dernière seulement">Dernière exécution</H2>
        <p className="m-0 text-meta text-muted-foreground">Le serveur ne garde que la trace de la dernière exécution, enregistrée avec l’état : après une lecture de mails ou un rejeu, c’est celle du dernier événement traité. Chaque valeur est montrée telle que le serveur l’a envoyée.</p>
        {app.trace.length === 0 ? <Callout><p className="m-0">Aucune exécution enregistrée.</p></Callout>
          : <ol className="m-0 flex list-none flex-col gap-2 p-0">{app.trace.map((e, i) => <TraceItem key={i} e={e} />)}</ol>}
      </section>
    </Page>
  )
}

const STAGE: Record<string, string> = { validation: "Erreur de validation", evaluation: "Erreur d’évaluation", tool: "Erreur de l’outil simulé" }

function TraceItem({ e }: { e: TraceEntry }) {
  const who = e.step ? `Étape ${e.step}` : "Exécution"
  const head = {
    condition: [`${who} · condition vraie`, "info"],
    skipped: [`${who} · ignorée (condition fausse)`, "muted"],
    completed: [`${who} · ${toolLabel(String(e.tool ?? "?"))}`, "ok"],
    error: [`${who} · ${STAGE[e.stage ?? ""] ?? "Erreur"}`, "bad"],
    final_state: ["État final", "muted"],
  }[e.status] as [string, "info" | "muted" | "ok" | "bad"] | undefined
  const [title, tone] = head ?? [`${who} · ${e.status}`, "muted"]
  return (
    <li className={cn("flex flex-col gap-1.5 rounded-lg border-l-2 bg-card px-3 py-2", tone === "bad" ? "border-destructive" : tone === "ok" ? "border-ok" : "border-border")}>
      <p className="m-0 flex flex-wrap items-center gap-2 font-medium">
        <Pill tone={tone}>{{ info: "condition", muted: e.status === "final_state" ? "fin" : "ignorée", ok: "fait (simulé)", bad: "erreur" }[tone]}</Pill>
        <span className="[overflow-wrap:anywhere]">{title}</span>
      </p>
      {e.status === "error" && <p className="m-0 text-destructive [overflow-wrap:anywhere]">{e.message ?? "(pas de message)"}{e.kind ? ` · type « ${e.kind} »` : ""}</p>}
      {e.condition != null && <p className="m-0 text-meta [overflow-wrap:anywhere]"><span className="text-muted-foreground">Condition </span><code className="rounded bg-code px-1 font-mono">{e.condition}</code></p>}
      {e.status === "final_state"
        ? <p className="m-0 text-meta text-muted-foreground">{plural(Array.isArray(e.tasks) ? e.tasks.length : 0, "tâche")} et {plural(Array.isArray(e.outbox) ? e.outbox.length : 0, "notification")} au total après cette exécution.</p>
        : (e.args != null || e.output != null) && (
          <details className="text-meta">
            <summary className="min-h-8 py-1 text-accent-text underline underline-offset-4">Arguments et résultat</summary>
            <pre className="m-0 mt-1 max-h-64 overflow-auto rounded bg-code p-2 font-mono whitespace-pre-wrap [overflow-wrap:anywhere]">{`Arguments : ${e.args === undefined ? "—" : pretty(e.args)}\nRésultat : ${e.output === undefined ? "—" : pretty(e.output)}`}</pre>
          </details>
        )}
    </li>
  )
}
