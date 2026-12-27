import { useState } from "react"
import { ShieldCheckIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { DisplayView } from "../display/display"
import { visible } from "../display/values"
import { why } from "../extensions/ask"
import { answerQuestion, Unknown, type OwnerQuestion, type Pressed, type Reply, type SendAsk } from "../extensions/client"
import { Reason } from "../extensions/words"
import { More, Observed } from "../ui"
import type { AgentQuestion, RunQuestion } from "./api"
import { ChooseList, listOf } from "./question-choose"
import { dateTimeFr } from "./owner-zone"
import { nameOf } from "./persona-names"

/**
 * What waits for the owner: one row on Aujourd'hui, one box to read it in, one way to answer, refuse or ignore it,
 * whichever work asks. Closing the box answers nothing. Once an app's agreement may have arrived without a reply,
 * he can only ask what became of it, with an answer that sends nothing.
 */
export function QuestionBox({ q, reply, later, close }: { q: OwnerQuestion; reply: (reply: Reply) => Promise<void>; later: () => void; close: () => void }) {
  const [lost, setLost] = useState(false)
  const [never, setNever] = useState(false)
  const [busy, setBusy] = useState(false)
  const [sending, setSending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const app = q.kind === "app"
  const answer = async (chosen: Reply) => {
    setBusy(true); setSending(chosen.reply === "allow"); setError(null)
    try { await reply(chosen) } catch (e) {
      // Only an app's refusal reads what became of an agreement: an agent's would refuse the call.
      if (app && chosen.reply === "allow" && e instanceof Unknown) setLost(true); else setError(why(e))
      setBusy(false); setSending(false)
    }
  }
  const title = lost ? "Résultat inconnu" : app ? "Envoyer ?" : q.kind === "agent" ? "Autorisation demandée" : q.text
  const status = lost ? "Vous avez répondu « Envoyer » et la réponse de Bosco s’est perdue : la demande est peut-être partie."
    : app ? (sending ? "Envoi en cours : la demande est peut-être déjà partie." : `Rien n’est encore parti.${unanswered(q)}`)
    : q.kind === "run" ? `Workflow ${q.from}. Réponse attendue avant ${dateTimeFr(q.expires_at!)}.` : q.text
  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) { if (lost) close(); else later() } }}>
      <DialogContent className="max-h-[calc(100dvh-1.5rem)] w-[calc(100vw-1.5rem)] max-w-lg grid-cols-[minmax(0,1fr)] overflow-auto" showCloseButton={false} data-section="question-box">
        <DialogHeader><DialogTitle>{title}</DialogTitle><DialogDescription>{q.kind === "agent" && !lost ? <a href={q.href} className="text-info">{status}</a> : status}</DialogDescription></DialogHeader>
        {q.kind === "app" && <SendCall ask={q.detail} lost={lost} sending={sending} never={never} setNever={setNever} />}
        {q.kind === "agent" && <AgentCall ask={q.detail} />}
        {q.kind === "run" && <RunCall question={q.detail} busy={busy} choose={(option) => void answer({ reply: "option", option })} />}
        {error && <div role="alert" className="text-destructive"><Reason text={error} /></div>}
        <DialogFooter className="flex-wrap">
          {lost ? <>
            <Button type="button" variant="outline" disabled={busy} onClick={close}>Fermer</Button>
            <Button type="button" disabled={busy} onClick={() => void answer({ reply: "refuse" })}>{busy ? "Un instant…" : "Demander à Bosco ce qu’il en est"}</Button>
          </> : <>
            {/* An app's « Ne pas envoyer » ends its question like « Ignorer » would. */}
            {!app && <Button type="button" variant="ghost" data-action="question-ignore" disabled={busy} onClick={() => void answer({ reply: "ignore" })}>Ignorer</Button>}
            <Button type="button" variant="outline" data-action="question-refuse" disabled={busy} onClick={() => void answer({ reply: "refuse" })}>
              {app ? "Ne pas envoyer" : q.kind === "run" && listOf(q.detail) ? "Aucun" : "Refuser"}
            </Button>
            {app && <Button type="button" disabled={busy} onClick={() => void answer({ reply: "allow", always: never })}>{busy ? "Un instant…" : "Envoyer"}</Button>}
            {q.kind === "agent" && q.detail.can_allow && <Button type="button" disabled={busy} onClick={() => void answer({ reply: "allow" })}>Autoriser une fois</Button>}
            {q.kind === "run" && !listOf(q.detail) && q.detail.options.map((option) => (
              <Button key={option} type="button" data-ask-option={option} disabled={busy}
                aria-label={`Répondre ${visible(option)}`} onClick={() => void answer({ reply: "option", option })}>{visible(option)}</Button>
            ))}
          </>}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

/** One question on Aujourd'hui. A conversation's is answered where it was asked. */
export function QuestionRow({ q, answered }: { q: OwnerQuestion; answered: (outcome: { text: string; bad: boolean }) => void }) {
  const [open, setOpen] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const reply = async (chosen: Reply) => {
    const done = await answerQuestion(q.id, chosen)
    setOpen(false)
    answered(outcomeOf(done))
  }
  const over = q.kind === "app" ? q.detail.over : undefined
  return (
    <div data-section="today-question" data-kind={q.kind} className="flex flex-col gap-2 rounded-xl border border-warn bg-card p-4 [overflow-wrap:anywhere]">
      <p className="m-0 font-medium">{q.kind === "conversation" ? nameOf(q.from) : q.from} attend votre réponse</p>
      <p className="m-0 text-muted-foreground">{q.text}</p>
      {over ? <p className="m-0">{over}</p> : q.kind === "app" && q.expires_at && <p className="m-0 text-meta text-muted-foreground">{unanswered(q).trim()}</p>}
      {error && <div role="alert" className="text-destructive"><Reason text={error} /></div>}
      {q.kind === "conversation"
        ? <a href={q.href} className="self-start text-info no-underline hover:underline">Ouvrir la conversation</a>
        : over ? <Button size="sm" variant="outline" className="self-start" onClick={() => void reply({ reply: "refuse" }).catch((e) => setError(why(e)))}>Retirer</Button>
        : <Button size="sm" variant="outline" className="self-start" onClick={() => setOpen(true)}>Voir la demande</Button>}
      {open && <QuestionBox q={q} reply={reply} later={() => setOpen(false)} close={() => setOpen(false)} />}
    </div>
  )
}

const unanswered = (q: OwnerQuestion) => q.expires_at ? ` Sans réponse avant le ${dateTimeFr(q.expires_at)}, rien ne partira.` : ""

function outcomeOf(done: Pressed) {
  if (done.question) return { text: "Le contenu a changé : rien n’est parti. Relisez la nouvelle demande.", bad: false }
  return { text: done.warn ?? ([done.sent, done.said].filter(Boolean).join(" ") || "C’est fait."), bad: !!done.warn }
}

const box = "m-0 max-w-full rounded-lg border bg-muted/40 px-3 py-2 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]"
const heading = "m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase"

/** What an app is about to send: what it wrote stays in its boxes, whole. */
function SendCall({ ask, lost, sending, never, setNever }: { ask: SendAsk; lost: boolean; sending: boolean; never: boolean; setNever: (never: boolean) => void }) {
  return (
    <>
      {ask.changed && !lost && !sending && <p role="status" className="m-0 font-medium">Votre accord ne vaut plus pour cet envoi : rien n’est parti. Relisez.</p>}
      <dl className="m-0 flex min-w-0 flex-col gap-2 [&_dd]:m-0 [&_dt]:text-meta [&_dt]:text-muted-foreground [&>div]:min-w-0 [&>div]:[overflow-wrap:anywhere]">
        <div><dt>Extension</dt><dd className="font-medium">{ask.extension}</dd></div>
        <div><dt>Bouton</dt><dd className="font-medium">{ask.button}</dd></div>
        <div><dt>Vers</dt><dd className="font-medium">{ask.target}</dd></div>
        {ask.request && ask.request.secrets.length > 0 && <div><dt>Avec votre clé</dt>{ask.request.secrets.map((s) => <dd key={s.header} className="font-medium">En-tête {s.header} : {[s.before, `votre secret « ${s.secret} »`, s.after].filter(Boolean).join(" + ")} (sa valeur n’est pas montrée)</dd>)}</div>}
      </dl>
      <section aria-label="Contenu envoyé" className="flex min-w-0 flex-col gap-2">
        <h3 className="m-0 font-medium">{lost ? "Contenu que vous aviez lu" : "Contenu envoyé, en entier"}</h3>
        {ask.fields.length === 0 && <p className="m-0">Aucun contenu.</p>}
        {ask.fields.map((field) => (
          <div key={field.name} className="min-w-0">
            <p className="m-0 font-mono text-meta text-muted-foreground [overflow-wrap:anywhere]">{field.name}</p>
            {/* Apart from the name, which could say the same words. */}
            {field.data && <p className="m-0 text-meta italic text-muted-foreground">Données, écrites en JSON :</p>}
            <pre className={box}>{field.value}</pre>
          </div>
        ))}
      </section>
      {!lost && <label className="flex items-start gap-2">
        <input type="checkbox" className="mt-1 size-4 shrink-0 accent-primary" checked={never} onChange={(e) => setNever(e.target.checked)} />
        <span>Ne plus demander<span className="block text-meta text-muted-foreground">{ask.request
          ? <>Ce bouton enverra ensuite sans rien montrer, à toute adresse couverte par « {ask.request.covers} », avec n’importe quel contenu, tant que l’extension ne change pas. {ask.request.covers.includes("*") ? "Chaque * désigne n’importe quel élément à cette place ; les paramètres après « ? » sont libres." : "Les paramètres après « ? » sont libres."} Retenu seulement si l’adresse répond. À retirer dans Administration › Droits.</>
          : "Ce bouton enverra ensuite sans rien montrer, quel que soit le contenu, tant que l’extension et l’outil ne changent pas. Retenu seulement si l’outil répond. À retirer dans Administration › Droits."}</span></span>
      </label>}
    </>
  )
}

/** The call an outside agent asks to make, whole. */
function AgentCall({ ask }: { ask: AgentQuestion }) {
  return (
    <>
      <p className="m-0 flex items-center gap-2 font-medium"><ShieldCheckIcon aria-hidden className="size-4 shrink-0" />{ask.agent} attend votre accord</p>
      <Observed block label={`Appel demandé par ${ask.agent}`}>
        <span className="flex min-w-0 flex-col gap-2">
          {(ask.parts ?? []).map((part, i) => (
            <span key={i} className="flex min-w-0 flex-col gap-0.5">
              <span className={heading}>{part.label}</span>
              {/* Laid out whole: a cut would hide the end of a call while it can be allowed. */}
              <pre className="m-0 rounded-md bg-muted px-2.5 py-1.5 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{part.text}</pre>
            </span>
          ))}
        </span>
      </Observed>
      {ask.why_not && <p className="m-0 text-meta text-warn">{ask.why_not} : vous pouvez seulement refuser.</p>}
      {ask.masked && <p className="m-0 text-meta text-warn">Un secret est masqué ici : l’appel réel le contient.</p>}
      {ask.can_allow && ask.allow_name && <p className="m-0 text-meta [overflow-wrap:anywhere]">« Autoriser une fois » choisit l’option que l’agent appelle « {ask.allow_name} ».</p>}
      <p className="m-0 text-meta text-muted-foreground">Sans réponse avant le {dateTimeFr(ask.expires_at)} : rien n’est accordé.</p>
    </>
  )
}

/**
 * What an `ask` step asks: its context as the engine lays it out, which is how Telegram shows it too, and the list to
 * choose from. The context comes from the run, and may quote a mail: it stands inside the mark of outside text, so
 * none of it reads as a sentence of Bosco. The exact value the answer is bound to is one click away.
 */
function RunCall({ question, busy, choose }: { question: RunQuestion; busy: boolean; choose: (option: string) => void }) {
  const request = question.request as { context?: unknown; choose?: { items?: unknown; unshown?: boolean } }
  const context = request.context
  const list = listOf(question)
  const display = list && question.display ? { ...question.display, blocks: question.display.blocks.slice(0, -1) } : question.display
  const exact = <pre data-ask-context-exact className="m-0 max-h-72 overflow-auto rounded-lg border bg-background p-3 font-mono text-meta leading-snug whitespace-pre-wrap [overflow-wrap:anywhere]">{visible(JSON.stringify(list ? { question: context, éléments: request.choose!.items } : context, null, 2))}</pre>
  return (
    <section data-section="question-ask" aria-label="Question posée" className="flex min-w-0 flex-col gap-2">
      <p className="m-0 text-meta text-muted-foreground">Étape <code className="font-mono">{question.subject.node_id}</code>{question.subject.iteration ? ` · itération ${question.subject.iteration}` : ""}</p>
      <div data-ask-context={context === undefined ? "empty" : ""} className="min-w-0">
        {context === undefined ? <p className="m-0 text-meta text-muted-foreground">Aucun contexte.</p>
          : <Observed block label="Données de l’exécution">{display ? <DisplayView literal display={display} /> : exact}</Observed>}
      </div>
      {context !== undefined && question.display && <More label="Les données exactes" className="max-w-none">{exact}</More>}
      {list && <>
        <p className="m-0 font-medium">Éléments à choisir, numérotés par Bosco</p>
        <ChooseList question={question} items={list} sending={busy} onAnswer={choose} />
        {request.choose!.unshown && <p className="m-0 text-meta text-muted-foreground">Certains champs de ces éléments ne sont pas affichés ; ils sont dans « Les données exactes ».</p>}
      </>}
    </section>
  )
}
