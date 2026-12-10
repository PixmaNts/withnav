import { ArrowRightIcon, BellSimpleIcon, ChatsCircleIcon, EnvelopeSimpleIcon, ArrowCounterClockwiseIcon, WarningIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { go, Page } from "../app"
import { useStore } from "../store"
import { cn } from "cn"
import { isEnabled, type Mail } from "../api"
import { BusyElsewhere, Callout, H1, H2, More, Pill, Spinner, StatusLine, When, money, plural, stamp } from "../ui"
import { AccountChip, Subject, isMasked } from "./mails"
import { TaskCard } from "./tasks"
import { DigestCard } from "./digest"
import { AskCard } from "./ask"

const READ_DAYS = 7
const READ_LIMIT = 30

/** Invoices to show first: by the last read time when the server sent one for every invoice, else most recently seen. */
function latestInvoices(mails: Mail[], n: number) {
  const list = mails.map((m, i) => ({ m, i })).filter(({ m }) => m.classification?.is_invoice)
  const timed = list.length > 0 && list.every(({ m }) => stamp(m.last_read_at))
  const at = (m: Mail) => new Date(stamp(m.last_read_at)!.iso).getTime()
  list.sort((x, y) => (timed ? at(y.m) - at(x.m) : 0) || y.i - x.i)
  return { items: list.slice(0, n).map(({ m }) => m), total: list.length, timed }
}

/**
 * A summary of what the server has saved: activity first when there is some, then the digest. Tasks and notifications
 * are dated only if the server sends a time with them (it does not today); the dated view of the last 24 hours is the
 * digest, built by the server from its event log.
 */
export function Today() {
  const { app, cards, current, mail, readMail, replay, runReplay, has, serverBusy } = useStore()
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
  const active = app.mails.length > 0 || app.tasks.length > 0 || app.outbox.length > 0
  const latest = latestInvoices(app.mails, 3)
  const running = app.workflows.filter(isEnabled).length
  const readingElsewhere = serverBusy("read_mail") && !mail.busy
  const digest = <><DigestCard modelConfigured={app.model_configured} /><AskCard /></>

  const needs = (
    <section aria-labelledby="t-needs" className="flex flex-col gap-3">
      <H2 id="t-needs" count={needYou}>À voir</H2>
      {pending?.state === "pending" && (
        <article aria-labelledby="t-prop" className="flex flex-col gap-2 rounded-xl border border-foreground/15 bg-card p-4 shadow-xs">
          <div className="flex flex-wrap items-center gap-2 text-meta text-muted-foreground"><Pill tone="accent">Changement à approuver</Pill></div>
          <h3 id="t-prop" className="m-0 text-lead font-semibold [overflow-wrap:anywhere]">{pending.proposal.workflow?.name ?? "Proposition sans workflow"}</h3>
          <p className="m-0 text-muted-foreground">{pending.proposal.errors.length ? `Non approuvable : ${plural(pending.proposal.errors.length, "erreur")}. Précisez votre demande.` : "Prête : lisez la règle puis approuvez-la ou refusez-la."}</p>
          <Button variant="outline" className="self-start" onClick={() => go("conversation")}>Ouvrir dans la conversation <ArrowRightIcon aria-hidden /></Button>
        </article>
      )}
      {open.map((t) => <TaskCard key={t.id} task={t} />)}
      {needYou === 0 && <p className="m-0 rounded-xl border border-dashed px-4 py-3 text-muted-foreground">Aucune tâche ouverte ni proposition en attente.</p>}
      {open.length > 0 && <More><p>{has("done")
        ? "Ces tâches ont été créées par une règle simulée. « Marquer terminée » ne change que leur état dans le prototype ; une règle approuvée (outil complete_task) peut aussi en clôturer une."
        : "Ces tâches ont été créées par une règle simulée. Ce serveur n’a pas de bouton « Terminé » : seule une règle approuvée (outil complete_task) peut en clôturer une."}</p></More>}
    </section>
  )

  return (
    <Page wide>
      <div className="grid gap-7 @3xl:grid-cols-[minmax(0,1fr)_19rem] @5xl:grid-cols-[minmax(0,1fr)_22rem]">
        <div className="flex min-w-0 flex-col gap-7">
          <H1 sub="Ce que l’assistant a lu et fait jusqu’ici." more={<>
            <p>État enregistré par le serveur, conservé entre deux redémarrages.</p>
            <p>{dated ? "Une date n’est affichée que si le serveur l’a transmise." : "Le serveur ne transmet pas de date pour les tâches et notifications : pour savoir ce qui s’est passé ces dernières 24 h, demandez le résumé."}</p>
          </>}>
            {needYou === 0 ? "Rien ne vous attend." : `${plural(needYou, "chose")} ${needYou === 1 ? "vous attend" : "vous attendent"}.`}
          </H1>

          {!app.model_configured && (
            <Callout tone="bad" title="Aucun modèle configuré">
              <p className="m-0">Définissez ASSISTANT_POC_MODEL_URL, ASSISTANT_POC_API_KEY et ASSISTANT_POC_MODEL puis redémarrez le serveur.</p>
            </Callout>
          )}

          {/* What needs the owner comes first; the activity counts and latest invoices sit in the side column. */}
          {active ? <>{needs}{digest}</> : <>{digest}{needs}</>}

          <section aria-labelledby="t-notes" className="flex flex-col gap-3">
            <H2 id="t-notes" count={app.outbox.length} aside="rien n’est parti">Notifications</H2>
            {app.outbox.length === 0 ? <p className="m-0 rounded-xl border border-dashed px-4 py-3 text-muted-foreground">Aucune notification.</p> : (
              <ol className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0" aria-label="Notifications, dans l’ordre où elles ont été produites">
                {app.outbox.map((n, i) => (
                  <li key={i} className="flex gap-3 px-4 py-3">
                    <BellSimpleIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
                    <div className="flex min-w-0 flex-col gap-0.5">
                      <p className="m-0 [overflow-wrap:anywhere]">{typeof n.text === "string" ? n.text : JSON.stringify(n.text)}</p>
                      <p className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">Pour {typeof n.owner === "string" ? n.owner : JSON.stringify(n.owner)}<When label="produite le" raw={n.sent_at} /></p>
                    </div>
                  </li>
                ))}
              </ol>
            )}
          </section>
        </div>

        <aside aria-label="Actions rapides et dernière exécution" className="flex min-w-0 flex-col gap-7">
          <section aria-labelledby="t-quick" className="flex flex-col gap-3">
            <H2 id="t-quick">Actions rapides</H2>
            <div className="flex flex-col gap-2 rounded-xl border bg-card p-4">
              <Button onClick={() => void readMail(READ_DAYS, READ_LIMIT)} disabled={mail.busy || readingElsewhere || !app.model_configured} className="justify-start" aria-describedby="t-read-hint">
                {mail.busy || readingElsewhere ? <Spinner /> : <EnvelopeSimpleIcon aria-hidden />}{mail.busy || readingElsewhere ? "Lecture en cours…" : `Lire les mails des ${READ_DAYS} derniers jours`}
              </Button>
              {readingElsewhere && <BusyElsewhere what="Une lecture des mails" />}
              <p id="t-read-hint" className="m-0 text-meta text-muted-foreground">Lecture seule · chaque mail est envoyé au modèle.</p>
              <More><p>{READ_LIMIT} mails au plus par compte et par dossier. Rien n’est marqué lu, déplacé ni supprimé. Chaque mail (expéditeur, objet, texte) est envoyé au modèle configuré pour être classé. Autre période dans <a className="text-accent-text underline underline-offset-4" href="#mails">Mails</a>.</p></More>
              <StatusLine note={mail.note} className="text-meta" />
              <hr className="my-1 border-t" />
              <Button variant="outline" onClick={() => go("conversation")} disabled={!app.model_configured} className="justify-start"><ChatsCircleIcon aria-hidden />Demander une règle</Button>
              <Button variant="outline" onClick={() => void runReplay()} disabled={replay.busy || running === 0} className="justify-start" aria-describedby="t-replay-hint">
                {replay.busy ? <Spinner /> : <ArrowCounterClockwiseIcon aria-hidden />}{replay.busy ? "Rejeu en cours…" : "Rejouer les workflows actifs"}
              </Button>
              <p id="t-replay-hint" className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">
                {app.workflows.length === 0 ? "Aucun workflow approuvé : approuvez d’abord une proposition."
                  : running === 0 ? "Tous les workflows sont en pause : rien à rejouer."
                    : `${plural(running, "workflow")} sur tous les mails enregistrés${running < app.workflows.length ? ", sauf ceux en pause" : ""}. Un par un dans Workflows.`}
              </p>
              <StatusLine note={replay.note} className="text-meta" />
            </div>
          </section>

          {active && (
            <section aria-labelledby="t-activity" className="flex flex-col gap-3">
              <H2 id="t-activity" aside={<><a className="underline-offset-4 hover:underline" href="#mails">Mails</a> · <a className="underline-offset-4 hover:underline" href="#taches">Tâches</a></>}>Activité enregistrée</H2>
              <dl className="m-0 grid grid-cols-3 gap-px overflow-hidden rounded-xl border bg-border @3xl:grid-cols-2">
                <Stat label="Mails lus" value={app.mails.length} />
                <Stat label="Factures" value={invoices} />
                <Stat label="Reçus" value={receipts} />
                <Stat label="Tâches ouvertes" value={open.length} strong={open.length > 0} />
                <Stat label="Terminées" value={done.length} />
                <Stat label="Notifications" value={app.outbox.length} />
                {open.some((t) => typeof t.amount === "number") && <Stat label="Montant ouvert" value={sumLabel(open)} wide />}
                {mailErrors > 0 && <Stat label="Mails en erreur" value={mailErrors} bad wide />}
              </dl>
            </section>
          )}

          {latest.total > 0 && (
            <section aria-labelledby="t-invoices" className="flex flex-col gap-3">
              <H2 id="t-invoices" count={latest.total} aside={<a className="underline-offset-4 hover:underline" href="#mails">Tous les mails</a>}>Dernières factures</H2>
              <ol className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0" aria-describedby="t-invoices-order">
                {latest.items.map((m, k) => (
                  <li key={k} className="grid grid-cols-[minmax(0,1fr)_auto] gap-x-3 px-3.5 py-2.5">
                    <div className="min-w-0">
                      <p className="m-0 font-medium [overflow-wrap:anywhere]"><Subject m={m} /></p>
                      <p className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">
                        {m.classification?.vendor ?? (m.sender && !isMasked(m) ? `de ${m.sender}` : "fournisseur inconnu")}
                        {m.classification?.due_date && <> · échéance {m.classification.due_date}</>}
                        <When label="lu le" raw={m.last_read_at} />
                      </p>
                      <AccountChip id={m.account_id} />
                    </div>
                    <span className="num text-end font-medium whitespace-nowrap">{money(m.classification?.amount, m.classification?.currency)}</span>
                  </li>
                ))}
              </ol>
              <p id="t-invoices-order" className="m-0 text-meta text-muted-foreground">{latest.timed ? "Les plus récemment lues d’abord." : "Les dernières enregistrées d’abord."}</p>
            </section>
          )}

          <section aria-labelledby="t-run" className="flex flex-col gap-2">
            <H2 id="t-run" aside={<a className="underline-offset-4 hover:underline" href="#workflows">Workflows</a>}>Dernière exécution</H2>
            {app.trace.length === 0 ? <p className="m-0 rounded-xl border border-dashed px-4 py-3 text-muted-foreground">Aucune exécution enregistrée.</p>
              : traceErrors ? <p className="m-0 flex items-start gap-2 rounded-xl border border-destructive/50 bg-destructive/6 p-4"><WarningIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-destructive" />Échec : {plural(traceErrors, "erreur")}. Détail dans Workflows.</p>
                : <p className="m-0 rounded-xl border bg-card p-4">Terminée sans erreur. <span className="text-muted-foreground">Seule la dernière est gardée.</span></p>}
          </section>
        </aside>
      </div>
    </Page>
  )
}

/** One cell of the activity panel: cells share hairlines (gap-px over the border colour) instead of seven boxes. */
function Stat({ label, value, bad, strong, wide }: { label: string; value: number | string; bad?: boolean; strong?: boolean; wide?: boolean }) {
  return (
    <div className={cn("flex flex-col gap-0.5 bg-card px-3 py-2", wide && "col-span-full", bad && "bg-destructive/6")}>
      <dt className="text-meta text-muted-foreground">{label}</dt>
      <dd className={cn("m-0 num font-heading text-lead font-semibold [overflow-wrap:anywhere]", bad && "text-destructive", strong && "text-accent-text")}>{value}</dd>
    </div>
  )
}

/** Sums per currency; amounts without a currency are summed apart instead of being mixed in. */
function sumLabel(tasks: { amount?: number; currency?: string | null }[]) {
  const by = new Map<string, number>()
  for (const t of tasks) if (typeof t.amount === "number") by.set(t.currency ?? "", (by.get(t.currency ?? "") ?? 0) + t.amount)
  return [...by].map(([c, a]) => money(a, c || null)).join(" + ")
}
