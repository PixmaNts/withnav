import { useEffect, useRef, useState } from "react"
import { PaperPlaneRightIcon, CheckCircleIcon, XCircleIcon, ClockCounterClockwiseIcon, WarningIcon, QuestionIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Textarea } from "@/components/ui/textarea"
import { Label } from "@/components/ui/label"
import { useStore, type Card, type Msg } from "../store"
import { Pill, WorkflowSteps, plural } from "../ui"

export function Conversation() {
  const { app, messages, cards, current, proposing, deciding, serverMayHold, propose } = useStore()
  const [text, setText] = useState("")
  const [error, setError] = useState("")
  const input = useRef<HTMLTextAreaElement>(null)
  const end = useRef<HTMLDivElement>(null)
  useEffect(() => { end.current?.scrollIntoView({ block: "end" }) }, [messages.length, proposing])
  if (!app) return null
  const noModel = !app.model_configured
  const pending = current !== null && cards[current]?.state === "pending"

  const send = async () => {
    const t = text.trim()
    if (!t) { setError("Écrivez une demande avant d’envoyer."); input.current?.focus(); return }
    if (proposing || deciding) return
    setError("")
    const ok = await propose(t)
    if (ok) setText("")
  }

  return (
    <div className="mx-auto flex h-full min-h-0 w-full max-w-3xl flex-col gap-3 p-4 @3xl:p-6">
      <header className="flex flex-col gap-1">
        <h1 className="m-0 font-heading text-title font-semibold tracking-tight">Conversation</h1>
        <p className="m-0 max-w-prose text-muted-foreground @max-xl:sr-only">Décrivez une règle en français (« quand un mail est une facture, crée une tâche »). L’assistant répond par une proposition exacte ; rien ne s’active sans votre approbation.</p>
      </header>
      {noModel && <p role="alert" className="m-0 flex items-start gap-2 rounded-md border border-destructive/50 bg-destructive/6 px-3 py-2"><WarningIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-destructive" />Aucun modèle configuré : le serveur refusera toute demande (HTTP 503).</p>}
      <div role="log" aria-label="Conversation avec l’assistant" aria-busy={proposing}
        className="flex min-h-48 flex-1 flex-col gap-4 overflow-auto rounded-xl border bg-card p-3 @lg:p-4">
        {messages.length === 0 ? (
          <p className="m-auto max-w-sm text-center text-muted-foreground">Aucun message. Décrivez une règle ; rien ne s’active sans votre approbation. La conversation n’est gardée que dans cet onglet. Le serveur garde en mémoire la dernière proposition en attente, sans l’enregistrer : elle disparaît s’il redémarre. Une règle approuvée, elle, est enregistrée.</p>
        ) : messages.map((m) => <Message key={m.id} m={m} card={m.proposal !== undefined ? cards[m.proposal] : undefined} />)}
        {proposing && <p className="shimmer m-0 text-muted-foreground">L’assistant prépare une proposition… (jusqu’à deux appels au modèle)</p>}
        <div ref={end} />
      </div>
      <p role="status" className="sr-only">{proposing ? "L’assistant prépare une proposition" : ""}</p>
      <form className="flex flex-col gap-1.5" noValidate onSubmit={(e) => { e.preventDefault(); void send() }}>
        <Label htmlFor="composer" className="font-medium">Votre demande <span aria-hidden className="text-muted-foreground">*</span></Label>
        <div className="flex items-end gap-2">
          <Textarea id="composer" ref={input} name="message" required value={text} rows={2} disabled={noModel}
            aria-invalid={error ? true : undefined} aria-describedby={cn("composer-hint", error && "composer-error")}
            onChange={(e) => { setText(e.target.value); if (error) setError("") }}
            onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) { e.preventDefault(); void send() } }}
            placeholder={noModel ? "Indisponible sans modèle" : pending ? "Précisez la proposition en attente…" : "Quand un mail est une facture…"}
            className="min-h-11 flex-1 resize-y" enterKeyHint="send" />
          <Button type="submit" size="icon-lg" aria-label="Envoyer la demande" disabled={noModel || proposing || deciding} className="size-11 shrink-0"><PaperPlaneRightIcon aria-hidden /></Button>
        </div>
        {error && <p id="composer-error" role="alert" className="m-0 text-meta text-destructive">{error}</p>}
        <p id="composer-hint" className="m-0 text-meta text-muted-foreground">
          <span className="@max-xl:hidden">Entrée pour envoyer, Maj+Entrée pour aller à la ligne. </span>{deciding ? "Envoi impossible pendant qu’une réponse à une proposition est en cours." : pending ? "Votre message modifie la proposition en attente, et la retire même s’il échoue." : serverMayHold ? "Une réponse s’est perdue : si le serveur garde encore une proposition, votre message la précisera ; sinon il en crée une nouvelle." : "Sans proposition en attente, votre message en crée une nouvelle."}
        </p>
      </form>
    </div>
  )
}

function Message({ m, card }: { m: Msg; card?: Card }) {
  if (m.who === "system") return (
    <p className={cn("m-0 flex items-start gap-2 self-center rounded-md bg-muted px-3 py-2 text-meta [overflow-wrap:anywhere]", m.tone === "bad" ? "text-destructive" : "text-muted-foreground")}>
      {m.tone === "bad" ? <WarningIcon aria-hidden className="mt-0.5 size-3.5 shrink-0" /> : <ClockCounterClockwiseIcon aria-hidden className="mt-0.5 size-3.5 shrink-0" />}{m.text}
    </p>
  )
  const mine = m.who === "owner"
  return (
    <div className={cn("flex max-w-[92%] flex-col gap-1", mine ? "items-end self-end" : "w-full self-start")}>
      <span className="text-meta text-muted-foreground">{mine ? "Vous" : "Assistant"}</span>
      <div className={cn("rounded-xl px-3.5 py-2.5 whitespace-pre-wrap [overflow-wrap:anywhere]", mine ? "bg-tint" : "border bg-background")}>{m.text}</div>
      {card && <ProposalCard card={card} />}
    </div>
  )
}

/**
 * The authorization card for one proposal: bound to its exact workflow and number. After an answer it keeps its
 * title, folds its options and says what was recorded; focus moves to that line. No undo.
 */
function ProposalCard({ card }: { card: Card }) {
  const { decide, proposing, deciding } = useStore()
  const { proposal: p, state } = card
  const status = useRef<HTMLDivElement>(null)
  const prev = useRef(state)
  useEffect(() => {
    // Only a decision moves focus; a card withdrawn by a new request leaves focus in the composer.
    if (prev.current === "sending" && state !== "pending" && state !== "sending") status.current?.focus()
    prev.current = state
  }, [state])
  const live = state === "pending" || state === "sending"
  const approvable = p.workflow !== null && p.errors.length === 0
  const title = p.workflow?.name ? String(p.workflow.name) : "Proposition sans workflow"
  return (
    <article aria-labelledby={`prop-${p.proposal_id}`} className={cn("mt-1 flex w-full flex-col gap-3 rounded-xl border bg-card p-4", live && "border-foreground/15 shadow-xs", live && !approvable && "border-destructive/50")}>
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-meta text-muted-foreground">
        <Pill tone={live ? "accent" : state === "unknown" || state === "uncertain" ? "warn" : "muted"}>{state === "unknown" || state === "uncertain" ? "Statut inconnu" : "Changement à approuver"}</Pill>
        <span>web uniquement · simulé</span>
        <span className="ml-auto font-mono">#{p.proposal_id}</span>
      </div>
      <h3 id={`prop-${p.proposal_id}`} className="m-0 text-lead font-semibold leading-snug [overflow-wrap:anywhere]">{title}</h3>
      {p.errors.length > 0 && (
        <div className="flex flex-col gap-1 rounded-md border border-destructive/50 bg-destructive/6 px-3 py-2">
          <p className="m-0 flex items-center gap-1.5 font-medium text-destructive"><WarningIcon aria-hidden className="size-4" />{plural(p.errors.length, "erreur")} : approbation impossible</p>
          <ul className="m-0 flex flex-col gap-0.5 pl-5 text-meta [overflow-wrap:anywhere]">{p.errors.map((e, i) => <li key={i}>{e}</li>)}</ul>
          {live && <p className="m-0 text-meta text-muted-foreground">Décrivez la correction dans votre prochain message : il modifiera cette proposition.</p>}
        </div>
      )}
      {p.workflow ? (
        <details open={live} className="rounded-lg border">
          <summary className="flex min-h-9 items-center gap-2 px-3 text-meta font-medium">Règle exacte · {plural(Array.isArray(p.workflow.steps) ? p.workflow.steps.length : 0, "étape")}</summary>
          <div className="border-t p-3"><WorkflowSteps workflow={p.workflow} /></div>
        </details>
      ) : <p className="m-0 text-muted-foreground">Le modèle n’a pas produit de workflow lisible.</p>}

      {live ? (
        <>
          <div className="grid grid-cols-[repeat(auto-fit,minmax(9rem,max-content))] gap-2">
            <Button onClick={() => void decide(p.proposal_id, true)} disabled={!approvable || state === "sending" || proposing || deciding} aria-label={`Approuver — proposition ${p.proposal_id}`}>
              <CheckCircleIcon aria-hidden />{state === "sending" ? "Envoi…" : "Approuver"}
            </Button>
            <Button variant="outline" onClick={() => void decide(p.proposal_id, false)} disabled={state === "sending" || proposing || deciding} aria-label={`Refuser — proposition ${p.proposal_id}`}>
              <XCircleIcon aria-hidden />Refuser
            </Button>
          </div>
          {proposing && state === "pending" && <p className="m-0 text-meta text-muted-foreground">Une demande est en cours : elle va modifier ou retirer cette proposition. Attendez sa réponse.</p>}
          {card.note && <p role="alert" className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">{card.note}</p>}
          <p className="m-0 text-meta text-muted-foreground">
            {approvable ? "Approuver active cette règle et l’enregistre sur disque, à la place de celle du même type. Ses outils sont factices : rien n’est envoyé ni payé." : "Seul le refus est possible tant qu’il reste des erreurs."}
          </p>
        </>
      ) : (
        <div ref={status} tabIndex={-1} role="status" className="flex flex-col gap-1 rounded-md bg-muted/60 px-3 py-2 outline-none focus-visible:ring-2 focus-visible:ring-ring">
          {state === "approved" && <span className="flex items-start gap-1.5 font-medium"><CheckCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-ok" />{card.note}</span>}
          {state === "refused" && <span className="flex items-start gap-1.5 font-medium"><XCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-muted-foreground" />{card.note}</span>}
          {state === "replaced" && <span>Retirée : une demande plus récente l’a remplacée sur le serveur. Elle ne peut plus être approuvée.</span>}
          {state === "gone" && <span className="text-destructive">{card.note}</span>}
          {state === "uncertain" && <span className="flex items-start gap-1.5"><QuestionIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-warn" /><span>Statut inconnu : la demande suivante n’a pas reçu de réponse. Le serveur garde peut-être encore cette proposition, ou l’a remplacée. Elle ne peut plus être approuvée d’ici ; votre prochaine demande précisera celle que le serveur garde, s’il en garde une.</span></span>}
          {state === "unknown" && <span className="flex items-start gap-1.5"><QuestionIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-warn" /><span><strong className="font-medium">Résultat inconnu.</strong> {card.note} <a className="text-accent-text underline underline-offset-4" href="#workflows">Voir les workflows actifs</a></span></span>}
        </div>
      )}
    </article>
  )
}
