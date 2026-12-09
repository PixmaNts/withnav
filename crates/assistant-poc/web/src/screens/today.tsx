import { ArrowRightIcon, BellSimpleIcon, ChatsCircleIcon, EnvelopeSimpleIcon, ArrowCounterClockwiseIcon, WarningIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { go, Page } from "../app"
import { useStore } from "../store"
import { Callout, H1, H2, Pill, StatusLine, When, money, plural, stamp } from "../ui"
import { TaskCard } from "./tasks"
import { DigestCard } from "./digest"

const READ_DAYS = 7
const READ_LIMIT = 30

/**
 * A summary of what the server has saved. Tasks and notifications are dated only if the server sends a time with them
 * (it does not today); the dated view of the last 24 hours is the digest, built by the server from its event log.
 */
export function Today() {
  const { app, cards, current, mail, readMail, replay, runReplay, approvedHere } = useStore()
  if (!app) return null
  const open = app.tasks.filter((t) => t.status !== "done")
  const done = app.tasks.filter((t) => t.status === "done")
  const pending = current !== null ? cards[current] : undefined
  const invoices = app.mails.filter((m) => m.classification?.is_invoice).length
  const receipts = app.mails.filter((m) => m.classification?.is_payment_receipt).length
  const mailErrors = app.mails.filter((m) => m.error).length
  const traceErrors = app.trace.filter((e) => e.status === "error").length
  const needYou = open.length + (pending?.state === "pending" ? 1 : 0)
  const dated = app.tasks.some((t) => stamp(t.created_at) || stamp(t.closed_at)) || app.outbox.some((n) => stamp(n.sent_at))

  return (
    <Page wide>
      <div className="grid gap-7 @3xl:grid-cols-[minmax(0,1fr)_19rem] @5xl:grid-cols-[minmax(0,1fr)_22rem]">
        <div className="flex min-w-0 flex-col gap-7">
          <H1 meta="État enregistré par le serveur, conservé entre deux redémarrages"
            sub={dated
              ? "Ce que l’assistant a lu et fait jusqu’ici. Une date n’est affichée que si le serveur l’a transmise."
              : "Ce que l’assistant a lu et fait jusqu’ici. Le serveur ne transmet pas de date pour les tâches et notifications : pour savoir ce qui s’est passé ces dernières 24 h, demandez le résumé."}>
            {needYou === 0 ? "Rien ne vous attend." : `${plural(needYou, "chose")} ${needYou === 1 ? "vous attend" : "vous attendent"}.`}
          </H1>

          {!app.model_configured && (
            <Callout tone="bad" title="Aucun modèle configuré">
              <p className="m-0">Sans modèle, l’assistant ne peut ni proposer de règle ni classer de mail. Définissez ASSISTANT_POC_MODEL_URL, ASSISTANT_POC_API_KEY et ASSISTANT_POC_MODEL puis redémarrez le serveur.</p>
            </Callout>
          )}

          <DigestCard modelConfigured={app.model_configured} />

          <section aria-labelledby="t-needs" className="flex flex-col gap-3">
            <H2 id="t-needs" count={needYou}>À voir</H2>
            {pending?.state === "pending" && (
              <article aria-labelledby="t-prop" className="flex flex-col gap-2 rounded-xl border border-foreground/15 bg-card p-4 shadow-xs">
                <div className="flex flex-wrap items-center gap-2 text-meta text-muted-foreground"><Pill tone="accent">Changement à approuver</Pill><span className="font-mono">#{pending.proposal.proposal_id}</span></div>
                <h3 id="t-prop" className="m-0 text-lead font-semibold [overflow-wrap:anywhere]">{pending.proposal.workflow?.name ?? "Proposition sans workflow"}</h3>
                <p className="m-0 text-muted-foreground">{pending.proposal.errors.length ? `Non approuvable en l’état : ${plural(pending.proposal.errors.length, "erreur")}. Précisez votre demande pour la corriger.` : "Prête : lisez la règle exacte puis approuvez-la ou refusez-la."}</p>
                <Button variant="outline" className="self-start" onClick={() => go("conversation")}>Ouvrir dans la conversation <ArrowRightIcon aria-hidden /></Button>
              </article>
            )}
            {open.map((t) => <TaskCard key={t.id} task={t} />)}
            {needYou === 0 && <p className="m-0 rounded-xl border border-dashed p-4 text-muted-foreground">Aucune tâche ouverte et aucune proposition en attente dans cet onglet.</p>}
            {open.length > 0 && <p className="m-0 text-meta text-muted-foreground">Ces tâches ont été créées par une règle simulée. Le prototype n’a pas de bouton « Terminé » : seule une règle approuvée (outil complete_task) peut en clôturer une.</p>}
          </section>

          <section aria-labelledby="t-notes" className="flex flex-col gap-3">
            <H2 id="t-notes" count={app.outbox.length} aside="simulées · rien n’est parti">Notifications</H2>
            {app.outbox.length === 0 ? <p className="m-0 rounded-xl border border-dashed p-4 text-muted-foreground">Aucune notification. Une règle avec l’outil notify en ajouterait ici.</p> : (
              <ol className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0" aria-label="Notifications simulées, dans l’ordre où elles ont été produites">
                {app.outbox.map((n, i) => (
                  <li key={i} className="flex gap-3 px-4 py-3">
                    <BellSimpleIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
                    <div className="flex min-w-0 flex-col gap-0.5">
                      <p className="m-0 [overflow-wrap:anywhere]">{typeof n.text === "string" ? n.text : JSON.stringify(n.text)}</p>
                      <p className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">Pour {typeof n.owner === "string" ? n.owner : JSON.stringify(n.owner)} · n° {i + 1}<When label="produite le" raw={n.sent_at} /> · simulée{n.delivered === true ? " (l’outil factice la dit « délivrée »)" : ""}</p>
                    </div>
                  </li>
                ))}
              </ol>
            )}
          </section>
        </div>

        <aside aria-label="Activité et actions rapides" className="flex min-w-0 flex-col gap-7">
          <section aria-labelledby="t-quick" className="flex flex-col gap-3">
            <H2 id="t-quick">Actions rapides</H2>
            <div className="flex flex-col gap-2 rounded-xl border bg-card p-4">
              <Button onClick={() => void readMail(READ_DAYS, READ_LIMIT)} disabled={mail.busy || !app.model_configured} className="justify-start">
                <EnvelopeSimpleIcon aria-hidden />{mail.busy ? "Lecture en cours…" : `Lire les mails des ${READ_DAYS} derniers jours`}
              </Button>
              <p className="m-0 text-meta text-muted-foreground">{READ_LIMIT} au plus, en lecture seule. Chaque mail est envoyé au modèle pour être classé ; autre période dans <a className="text-accent-text underline underline-offset-4" href="#mails">Mails</a>.</p>
              <StatusLine note={mail.note} className="text-meta" />
              <hr className="my-1 border-t" />
              <Button variant="outline" onClick={() => go("conversation")} disabled={!app.model_configured} className="justify-start"><ChatsCircleIcon aria-hidden />Demander une règle</Button>
              <Button variant="outline" onClick={() => void runReplay()} disabled={replay.busy || app.workflows.length === 0} className="justify-start" aria-describedby="t-replay-hint">
                <ArrowCounterClockwiseIcon aria-hidden />{replay.busy ? "Rejeu en cours…" : "Rejouer le dernier workflow approuvé"}
              </Button>
              <p id="t-replay-hint" className="m-0 text-meta text-muted-foreground">
                {app.workflows.length === 0 ? "Aucun workflow actif : approuvez d’abord une proposition." : `Seulement le plus récemment approuvé${approvedHere ? ` (« ${approvedHere.name} » dans cet onglet)` : ""}, sur tous les mails enregistrés.`}
              </p>
              <StatusLine note={replay.note} className="text-meta" />
            </div>
          </section>

          <section aria-labelledby="t-mail" className="flex flex-col gap-2">
            <H2 id="t-mail" aside={<a className="underline-offset-4 hover:underline" href="#mails">Mails</a>}>Mails enregistrés</H2>
            {app.mails.length === 0 ? <p className="m-0 rounded-xl border border-dashed p-4 text-muted-foreground">Aucun mail lu pour l’instant. Chaque lecture ajoute ici les mails qu’elle trouve.</p> : (
              <ul className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0">
                <Line label="Mails lus, toutes lectures" value={app.mails.length} />
                <Line label="Factures" value={invoices} />
                <Line label="Reçus de paiement" value={receipts} />
                <Line label="En erreur" value={mailErrors} bad={mailErrors > 0} />
              </ul>
            )}
          </section>

          <section aria-labelledby="t-tasks" className="flex flex-col gap-2">
            <H2 id="t-tasks" aside={<a className="underline-offset-4 hover:underline" href="#taches">Tâches</a>}>Tâches</H2>
            <ul className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0">
              <Line label="Ouvertes" value={open.length} />
              <Line label="Terminées" value={done.length} />
              {open.some((t) => typeof t.amount === "number") && <Line label="Montant des ouvertes" value={sumLabel(open)} />}
            </ul>
          </section>

          <section aria-labelledby="t-run" className="flex flex-col gap-2">
            <H2 id="t-run" aside={<a className="underline-offset-4 hover:underline" href="#workflows">Workflows</a>}>Dernière exécution</H2>
            {app.trace.length === 0 ? <p className="m-0 rounded-xl border border-dashed p-4 text-muted-foreground">Aucune exécution enregistrée.</p>
              : traceErrors ? <p className="m-0 flex items-start gap-2 rounded-xl border border-destructive/50 bg-destructive/6 p-4"><WarningIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-destructive" />La toute dernière exécution a échoué ({plural(traceErrors, "erreur")}). Détail dans Workflows.</p>
                : <p className="m-0 rounded-xl border bg-card p-4">La toute dernière exécution s’est terminée sans erreur. <span className="text-muted-foreground">Seule celle-ci est gardée.</span></p>}
          </section>
        </aside>
      </div>
    </Page>
  )
}

function Line({ label, value, bad }: { label: string; value: number | string; bad?: boolean }) {
  return <li className="flex items-center justify-between gap-3 px-4 py-2.5"><span className="text-muted-foreground">{label}</span><span className={bad ? "num font-medium text-destructive" : "num font-medium"}>{value}</span></li>
}

/** Sums per currency; amounts without a currency are summed apart instead of being mixed in. */
function sumLabel(tasks: { amount?: number; currency?: string | null }[]) {
  const by = new Map<string, number>()
  for (const t of tasks) if (typeof t.amount === "number") by.set(t.currency ?? "", (by.get(t.currency ?? "") ?? 0) + t.amount)
  return [...by].map(([c, a]) => money(a, c || null)).join(" + ")
}
