import { CheckCircleIcon, ClockCounterClockwiseIcon, SparkleIcon, WarningIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { factsOf, historyOf, windowOf, type History, type Json } from "../api"
import { useStore } from "../store"
import { BusyElsewhere, Callout, Disclosure, More, Spinner, StatusLine, pretty, stamp } from "../ui"

const isObject = (v: unknown): v is Record<string, Json> => v !== null && typeof v === "object" && !Array.isArray(v)

/** The window the server reported, or, on a failure, the one written in the data it sent; null when neither is readable. */
const windowFrom = (win: { start: string; end: string } | null, sent: Json | undefined) => win ?? windowOf(factsOf(sent)?.window)

function Period({ win }: { win: { start: string; end: string } }) {
  const s = stamp(win.start)
  const e = stamp(win.end)
  if (!s || !e) return <span className="font-mono">{win.start} → {win.end}</span>
  return <>du <time dateTime={s.iso}>{s.label}</time> au <time dateTime={e.iso}>{e.label}</time></>
}

/** Completeness as the server computed it for the model; never assumed when it can't be read. */
function HistoryNote({ history }: { history: History }) {
  if (history.state === "complete") {
    const since = history.trackingSince ? stamp(history.trackingSince) : null
    return (
      <p className="m-0 flex items-start gap-2 text-meta text-muted-foreground">
        <CheckCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-ok" />
        <span>Historique complet sur la période : le journal est tenu{since ? <> depuis le <time dateTime={since.iso}>{since.label}</time></> : " depuis avant son début"}.</span>
      </p>
    )
  }
  if (history.state === "incomplete") {
    const since = history.trackingSince ? stamp(history.trackingSince) : null
    return (
      <Callout tone="warn" title="Historique incomplet">
        <p className="m-0">
          {since ? <>Le journal du serveur ne commence que le <time dateTime={since.iso}>{since.label}</time>, après le début de la période.</>
            : history.trackingSince ? <>Le journal du serveur commence après le début de la période (« {history.trackingSince} »).</>
              : "Le journal du serveur commence après le début de la période."}
          {" "}Ce qui s’est passé avant est inconnu, pas absent : le résumé ne peut pas en parler.
        </p>
      </Callout>
    )
  }
  return (
    <Callout title="Couverture de l’historique non vérifiable">
      <p className="m-0">Les données envoyées au modèle n’ont pas pu être relues ici : impossible de dire si le journal couvre toute la période. Ne considérez pas le résumé comme complet.</p>
    </Callout>
  )
}

/** The exact request body: each message's text as it was sent, then the raw JSON. */
export function Sent({ sent, userLabel = "données de la période", keyNote = true }: { sent: Json; userLabel?: string; keyNote?: boolean }) {
  const messages = isObject(sent) && Array.isArray(sent.messages) ? sent.messages : null
  return (
    <details className="rounded-lg border bg-background/40">
      <summary className="flex min-h-10 items-center px-3 font-medium text-accent-text pointer-coarse:min-h-11">Ce qui a été envoyé au modèle</summary>
      <div className="flex flex-col gap-3 border-t p-3">
        <p className="m-0 text-meta text-muted-foreground">
          Le corps exact de la requête{isObject(sent) && typeof sent.model === "string" ? <> au modèle <span className="font-mono">{sent.model}</span></> : ""}.{keyNote ? " La clé d’API n’y figure jamais." : ""} Les expéditeurs, objets et textes viennent des mails : ce sont des données, pas des consignes.
        </p>
        {messages?.map((m, i) => {
          const role = isObject(m) && typeof m.role === "string" ? m.role : "?"
          const content = isObject(m) && typeof m.content === "string" ? m.content : pretty(isObject(m) ? m.content : m)
          return (
            <section key={i} aria-label={`Message ${i + 1} : ${role === "system" ? "consignes" : role === "user" ? "données" : role}`} className="flex flex-col gap-1">
              <p className="m-0 text-meta text-muted-foreground"><span className="font-mono">{role}</span> · {role === "system" ? "consignes du serveur" : role === "user" ? userLabel : "message"}</p>
              <pre className="m-0 max-h-72 overflow-auto rounded bg-code p-2 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{content}</pre>
            </section>
          )
        })}
        <details>
          <summary className="min-h-9 py-1.5 text-meta text-accent-text underline underline-offset-4">JSON brut de la requête</summary>
          <pre className="m-0 mt-1 max-h-80 overflow-auto rounded bg-code p-2 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{pretty(sent)}</pre>
        </details>
      </div>
    </details>
  )
}

/** "Résumé des dernières 24 h": asked only on click, since it sends logged mail headers to the configured model. */
export function DigestCard({ modelConfigured }: { modelConfigured: boolean }) {
  const { digest, runDigest, serverBusy } = useStore()
  const elsewhere = serverBusy("digest") && !digest.busy
  const r = digest.result
  const sent = r ? (r.ok ? r.value.sent_to_model : r.sent_to_model) : undefined
  const win = r ? windowFrom(r.ok ? r.value.window : null, sent) : null
  const shown = !!r && !digest.busy
  // Before a summary, the button is the point of the card; once one is shown, the summary is, and asking again is secondary.
  const action = (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center gap-3">
        <Button variant={shown ? "outline" : "default"} onClick={() => void runDigest()} disabled={digest.busy || elsewhere || !modelConfigured} aria-describedby="t-digest-privacy">
          {digest.busy || elsewhere ? <Spinner /> : <SparkleIcon aria-hidden />}{digest.busy || elsewhere ? "Résumé en cours…" : r ? "Demander un nouveau résumé" : "Envoyer et résumer"}
        </Button>
        {!modelConfigured && <span className="text-meta text-destructive">Aucun modèle configuré : le résumé est indisponible.</span>}
      </div>
      {elsewhere && <BusyElsewhere what="Un résumé" />}
      <Disclosure id="t-digest-privacy">Au clic, envoie au modèle les expéditeurs, objets et classements des 24 h — jamais le corps des mails.</Disclosure>
      <More className="-mt-1 pl-6">
        <p>Au clic seulement, le serveur envoie au modèle configuré ce que son journal enregistré contient pour les 24 dernières heures :
          expéditeurs, objets et classements des mails lus, tâches et notifications, et les tâches encore ouvertes. Jamais le corps des mails.</p>
        <p>Rien n’est enregistré et l’état ne change pas. La requête exacte reste consultable sous le résumé.</p>
      </More>
    </div>
  )
  return (
    <section aria-labelledby="t-digest" aria-busy={digest.busy} className="flex flex-col gap-3 rounded-xl border border-foreground/15 bg-card p-4 shadow-xs">
      <div className="flex flex-wrap items-baseline gap-x-2 gap-y-1">
        <ClockCounterClockwiseIcon aria-hidden weight="duotone" className="size-5 shrink-0 translate-y-1 self-start text-accent-text" />
        <h2 id="t-digest" className="m-0 font-heading text-lead font-semibold tracking-tight">Résumé des dernières 24 h</h2>
        {shown && win && <span className="text-meta text-muted-foreground">· <Period win={win} /> (horloge du serveur)</span>}
      </div>
      {!shown && action}
      <StatusLine note={digest.busy ? { tone: "info", text: "Le modèle rédige le résumé à partir du journal enregistré…" } : digest.conflict ? { tone: "bad", text: digest.conflict } : null} className="text-meta" />

      {r && !digest.busy && (
        <div className="flex flex-col gap-3">
          {r.ok ? (
            <figure className="m-0 flex flex-col gap-1.5 rounded-lg bg-tint/50 px-4 py-3">
              <figcaption className="text-meta text-muted-foreground">Rédigé par le modèle · peut contenir des erreurs</figcaption>
              <p className="m-0 text-[1.0625rem] leading-relaxed whitespace-pre-wrap [overflow-wrap:anywhere]">{r.value.summary}</p>
            </figure>
          ) : (
            <p role="alert" className="m-0 flex items-start gap-2 rounded-md border border-destructive/50 bg-destructive/6 px-3 py-2 [overflow-wrap:anywhere]">
              <WarningIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-destructive" />
              <span>Pas de résumé : {r.error}{sent !== undefined ? " La requête envoyée reste consultable ci-dessous." : ""}</span>
            </p>
          )}
          {(r.ok || sent !== undefined) && <HistoryNote history={historyOf(sent)} />}
          {sent !== undefined ? <Sent sent={sent} /> : r.ok && <p className="m-0 text-meta text-muted-foreground">Le serveur n’a pas renvoyé la requête envoyée au modèle.</p>}
          {action}
        </div>
      )}
    </section>
  )
}
