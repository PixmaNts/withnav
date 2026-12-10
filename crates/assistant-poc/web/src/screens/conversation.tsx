import { useEffect, useRef, useState } from "react"
import { PaperPlaneRightIcon, CheckCircleIcon, XCircleIcon, ClockCounterClockwiseIcon, WarningIcon, QuestionIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Textarea } from "@/components/ui/textarea"
import { Label } from "@/components/ui/label"
import { ArrowClockwiseIcon } from "@phosphor-icons/react"
import type { ConversationLine } from "../api"
import { useStore, type Card, type Msg } from "../store"
import { BusyElsewhere, Divider, Loading, More, Pill, RuleSentence, Spinner, Unverified, WorkflowSteps, plural, stamp } from "../ui"
import { CHAT_COLUMN, CoordinatorChat } from "./coordinator"
import { useConnection, type Connection } from "../withnav/connection"
import { createSession, forgetCredential, openCoordinator, type NewResult } from "../withnav/bootstrap"

type Coordinator = { state: "off" } | { state: "checking" } | { state: "absent" } | { state: "error"; message: string } | { state: "ready"; connection: Connection; stopped: boolean; workspace: string | null }

/** Only the capabilities list gates the coordinator: an older server gets no request it doesn't know. */
export const hasCoordinator = (caps: string[] | null | undefined) => !!caps?.includes("coordinator")

/**
 * The Coordinator chat when the server lists "coordinator" and gives the coordinator's session; the proposal chat
 * otherwise. A connection set directly (tests, the dev mock) is used as is. Else the page asks the prototype for a
 * pairing code and the coordinator's session id, pairs on its own origin and reads that session
 * (withnav/bootstrap.ts). A 404 or an answer without session_id keeps the proposal chat.
 */
export function Conversation() {
  const { app } = useStore()
  const gated = hasCoordinator(app?.capabilities)
  const connected = useConnection()
  const injected = gated ? connected : null
  const [co, setCo] = useState<Coordinator>({ state: "off" })
  const [attempt, setAttempt] = useState(0)
  useEffect(() => {
    if (!gated || injected) { setCo({ state: "off" }); return }
    let live = true
    setCo({ state: "checking" })
    void openCoordinator().then((r) => {
      if (!live) return
      if (r.kind === "absent") setCo({ state: "absent" })
      else if (r.kind === "ok") setCo({ state: "ready", connection: r.connection, stopped: r.stopped, workspace: r.workspace })
      else setCo({ state: "error", message: r.message })
    })
    return () => { live = false }
  }, [gated, injected, attempt])
  // A refused credential is dropped and a new code asked for, on the owner's click only.
  const repair = () => { forgetCredential(); setAttempt((n) => n + 1) }
  // Opens the conversation connect names now (the most recent one), keeping the credential.
  const reopen = () => setAttempt((n) => n + 1)
  // The old conversation stays on screen until the server has acknowledged the new one; then the chat is remounted on
  // the new id, which closes the old stream.
  const startNew = async (): Promise<NewResult> => {
    if (co.state !== "ready" || !co.workspace) return { kind: "rejected", status: 0, message: "Espace de travail du coordinateur inconnu." }
    const r = await createSession(co.connection, co.workspace)
    if (r.kind === "ok") setCo({ state: "ready", connection: r.connection, stopped: false, workspace: co.workspace })
    return r
  }
  if (injected) return <CoordinatorChat connection={injected} />
  if (co.state === "ready") return <CoordinatorChat key={co.connection.sessionId} connection={co.connection} stopped={co.stopped} onRepair={repair}
    onNew={co.workspace ? startNew : undefined} onReopen={reopen} />
  if (co.state === "checking") return <div className={cn(CHAT_COLUMN, "py-4")}><Loading rows={2} label="Ouverture de la conversation du coordinateur" /></div>
  return (
    <>
      {co.state === "error" && (
        <div role="alert" className="mx-auto mt-3 flex w-[calc(100%-2rem)] max-w-3xl flex-wrap items-center gap-2 rounded-md border border-warn/50 bg-warn/8 px-3 py-2 text-meta [overflow-wrap:anywhere]">
          <WarningIcon aria-hidden className="size-4 shrink-0 text-warn" /><span className="min-w-0 flex-1">Coordinateur indisponible : {co.message}</span>
          <Button variant="outline" size="sm" onClick={() => setAttempt((n) => n + 1)}><ArrowClockwiseIcon aria-hidden />Réessayer</Button>
        </div>
      )}
      <ProposalChat />
    </>
  )
}

function ProposalChat() {
  const { app, messages, cards, current, proposing, deciding, serverMayHold, propose, transcript, loadTranscript, recheck, serverBusy } = useStore()
  const [text, setText] = useState("")
  const [error, setError] = useState("")
  const input = useRef<HTMLTextAreaElement>(null)
  const end = useRef<HTMLDivElement>(null)
  useEffect(() => { end.current?.scrollIntoView({ block: "end" }) }, [messages.length, proposing, transcript.lines.length])
  if (!app) return null
  const noModel = !app.model_configured
  const pending = current !== null && cards[current]?.state === "pending"
  const reading = transcript.status === "loading"
  const saved = transcript.status === "ready"
  const elsewhere = serverBusy("propose") && !proposing
  const history = saved ? transcript.lines : []
  // A live card is shown once: under this tab's own message when there is one, else under the saved line.
  const liveIds = new Set(messages.flatMap((m) => (m.proposal !== undefined ? [m.proposal] : [])))

  const send = async () => {
    const t = text.trim()
    if (!t) { setError("Écrivez une demande avant d’envoyer."); input.current?.focus(); return }
    if (proposing || deciding || reading || elsewhere) return
    setError("")
    const ok = await propose(t)
    if (ok) setText("")
  }

  return (
    <div className="mx-auto flex min-h-full w-full max-w-3xl shrink-0 flex-col gap-3 px-4 pt-4 @3xl:px-6 @3xl:pt-6">
      <header className="flex flex-col gap-1">
        <h1 className="m-0 font-heading text-title font-semibold tracking-tight">Conversation</h1>
        <p className="m-0 max-w-prose text-muted-foreground @max-xl:sr-only">Décrivez une règle en français (« quand un mail est une facture, crée une tâche »). L’assistant répond par une proposition exacte ; rien ne s’active sans votre approbation.</p>
      </header>
      {noModel && <p role="alert" className="m-0 flex items-start gap-2 rounded-md border border-destructive/50 bg-destructive/6 px-3 py-2"><WarningIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-destructive" />Aucun modèle configuré : le serveur refusera toute demande (HTTP 503).</p>}
      <div role="log" aria-label="Conversation avec l’assistant" aria-busy={proposing}
        className="flex min-h-48 flex-1 flex-col gap-4 rounded-xl border bg-card p-3 @lg:p-4">
        {reading ? <Loading rows={2} label="Lecture de la conversation enregistrée" /> : <>
          {transcript.status === "unverified" && (
            <div className="self-center"><Unverified what="Conversation enregistrée" checking={false} onRetry={() => void recheck(["conversation"])} /></div>
          )}
          {transcript.status === "error" && (
            <div role="alert" className="flex flex-col items-start gap-2 self-center rounded-md border border-destructive/50 bg-destructive/6 px-3 py-2 text-meta [overflow-wrap:anywhere]">
              <span className="flex items-start gap-2"><WarningIcon aria-hidden className="mt-0.5 size-3.5 shrink-0 text-destructive" />Conversation enregistrée illisible : {transcript.error} Les messages d’avant ne sont pas affichés.</span>
              <Button variant="outline" size="sm" onClick={() => void loadTranscript()}><ArrowClockwiseIcon aria-hidden />Relire</Button>
            </div>
          )}
          {history.length > 0 && <Divider>Conversation enregistrée par le serveur</Divider>}
          {history.map((l, i) => {
            const card = l.proposal_id !== null && !liveIds.has(l.proposal_id) ? cards[l.proposal_id] : undefined
            return <SavedLine key={`h-${i}`} line={l} card={card} />
          })}
          {history.length > 0 && messages.length > 0 && <Divider>Dans cet onglet</Divider>}
          {history.length === 0 && messages.length === 0 ? (
            <p className="m-auto max-w-sm text-center text-muted-foreground">{saved
              ? "Aucun message. Décrivez une règle ; rien ne s’active sans votre approbation. Le serveur enregistre la conversation, mais garde la proposition en attente en mémoire seulement : elle disparaît s’il redémarre. Une règle approuvée, elle, est enregistrée."
              : transcript.status === "unverified" || transcript.status === "error"
                ? "Aucun message dans cet onglet. Décrivez une règle ; rien ne s’active sans votre approbation."
                : "Aucun message. Décrivez une règle ; rien ne s’active sans votre approbation. La conversation n’est gardée que dans cet onglet. Le serveur garde en mémoire la dernière proposition en attente, sans l’enregistrer : elle disparaît s’il redémarre. Une règle approuvée, elle, est enregistrée."}</p>
          ) : messages.map((m) => <Message key={m.id} m={m} card={m.proposal !== undefined ? cards[m.proposal] : undefined} />)}
        </>}
        {proposing && <p className="shimmer m-0 text-muted-foreground">L’assistant prépare une proposition… (jusqu’à deux appels au modèle)</p>}
        <div ref={end} />
      </div>
      <p role="status" className="sr-only">{proposing ? "L’assistant prépare une proposition" : ""}</p>
      {/* The main panel scrolls the whole conversation; the composer stays at its bottom edge. */}
      <form className="sticky bottom-0 flex flex-col gap-1.5 bg-background pt-1 pb-4 @3xl:pb-6" noValidate onSubmit={(e) => { e.preventDefault(); void send() }}>
        <Label htmlFor="composer" className="font-medium">Votre demande <span aria-hidden className="text-muted-foreground">*</span></Label>
        <div className="flex items-end gap-2">
          <Textarea id="composer" ref={input} name="message" required value={text} rows={2} disabled={noModel}
            aria-invalid={error ? true : undefined} aria-describedby={cn("composer-hint", error && "composer-error")}
            onChange={(e) => { setText(e.target.value); if (error) setError("") }}
            onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) { e.preventDefault(); void send() } }}
            placeholder={noModel ? "Indisponible sans modèle" : pending ? "Précisez la proposition en attente…" : "Quand un mail est une facture…"}
            className="min-h-11 flex-1 resize-y" enterKeyHint="send" />
          <Button type="submit" size="icon-lg" aria-label="Envoyer la demande" disabled={noModel || proposing || deciding || reading || elsewhere} className="size-11 shrink-0">{proposing || elsewhere ? <Spinner /> : <PaperPlaneRightIcon aria-hidden />}</Button>
        </div>
        {elsewhere && <BusyElsewhere what="Une demande de workflow" />}
        {error && <p id="composer-error" role="alert" className="m-0 text-meta text-destructive">{error}</p>}
        <p id="composer-hint" className="m-0 text-meta text-muted-foreground">
          <span className="@max-xl:hidden">Entrée pour envoyer, Maj+Entrée pour aller à la ligne. </span>{reading ? "Envoi possible une fois la conversation enregistrée relue." : deciding ? "Envoi impossible pendant qu’une réponse à une proposition est en cours." : pending ? "Votre message modifie la proposition en attente, et la retire même s’il échoue." : serverMayHold ? "Une réponse s’est perdue : si le serveur garde encore une proposition, votre message la précisera ; sinon il en crée une nouvelle." : "Sans proposition en attente, votre message en crée une nouvelle."}
        </p>
      </form>
    </div>
  )
}

/**
 * A line of the saved conversation. Only text and a proposal number were saved, never the rule or its status, so a
 * saved proposal is shown as history and cannot be approved from here, unless this tab received it itself.
 */
function SavedLine({ line, card }: { line: ConversationLine; card?: Card }) {
  const mine = line.role === "owner"
  const at = stamp(line.at)
  return (
    <div className={cn("flex max-w-[92%] flex-col gap-1", mine ? "items-end self-end" : "w-full self-start")}>
      <span className="text-meta text-muted-foreground">{mine ? "Vous" : "Assistant"}{at && <> · <time dateTime={at.iso}>{at.label}</time></>}</span>
      <div className={cn("rounded-xl px-3.5 py-2.5 whitespace-pre-wrap [overflow-wrap:anywhere]", mine ? "bg-tint/70" : "border bg-background")}>{line.text}</div>
      {card ? <ProposalCard card={card} />
        : line.proposal_id !== null && (
          <p className="m-0 flex flex-wrap items-center gap-2 rounded-md bg-muted/60 px-3 py-2 text-meta text-muted-foreground">
            <Pill>Proposition</Pill>
            <span>Historique : la règle et sa décision ne sont pas enregistrées ici, elle ne peut pas être approuvée depuis cette ligne. Voir les <a className="text-accent-text underline underline-offset-4" href="#workflows">workflows actifs</a>.</span>
          </p>
        )}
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
        <Pill tone={live ? "accent" : state === "unknown" || state === "uncertain" ? "warn" : "muted"}>{state === "unknown" || state === "uncertain" ? "Statut inconnu" : live ? "Changement à approuver" : "Proposition"}</Pill>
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
        <>
          <RuleSentence workflow={p.workflow} />
          <More label={`Détails : règle exacte · ${plural(Array.isArray(p.workflow.steps) ? p.workflow.steps.length : 0, "étape")}`}>
            <div className="rounded-lg border bg-background p-3 text-body text-foreground">
              <WorkflowSteps workflow={p.workflow} />
              <p className="mt-2 text-meta text-muted-foreground">Proposition n° {p.proposal_id} pour le serveur.</p>
            </div>
          </More>
        </>
      ) : <p className="m-0 text-muted-foreground">Le modèle n’a pas produit de workflow lisible.</p>}

      {live ? (
        <>
          <div className="grid grid-cols-[repeat(auto-fit,minmax(9rem,max-content))] gap-2">
            <Button onClick={() => void decide(p.proposal_id, true)} disabled={!approvable || state === "sending" || proposing || deciding} aria-label={`Approuver : ${title}`}>
              {state === "sending" ? <Spinner /> : <CheckCircleIcon aria-hidden />}{state === "sending" ? "Envoi…" : "Approuver"}
            </Button>
            <Button variant="outline" onClick={() => void decide(p.proposal_id, false)} disabled={state === "sending" || proposing || deciding} aria-label={`Refuser : ${title}`}>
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
