import { useEffect, useLayoutEffect, useRef, useState } from "react"
import {
  ArrowClockwiseIcon, CaretDownIcon, ChatCircleTextIcon, CheckCircleIcon, EnvelopeSimpleIcon, FlowArrowIcon, PaperPlaneRightIcon,
  FileTextIcon, PencilSimpleIcon, QuestionIcon, ShieldWarningIcon, SparkleIcon, StopIcon, WarningCircleIcon, WarningIcon, WifiSlashIcon, XCircleIcon,
} from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Textarea } from "@/components/ui/textarea"
import { Label } from "@/components/ui/label"
import { Markdown } from "../lib/markdown"
import { useStore } from "../store"
import { useCoordinator, type Link } from "../coordinator/store"
import { approvable, hasOutput, type Block, type OwnerItem, type PermissionBlock, type PermissionOption, type ProposalBlock, type ToolBlock, type TurnItem } from "../coordinator/model"
import { Loading, More, Pill, RuleSentence, Spinner, StatusLine, WorkflowSteps, plural, pretty, stamp } from "../ui"

/** Three starting points, one per kind of request; a click fills the composer, sending stays the owner's act. */
export const EXAMPLES = [
  { icon: ChatCircleTextIcon, label: "Une question", text: "Qu’est-ce que tu peux faire pour moi, et qu’est-ce que tu ne fais jamais sans me demander ?" },
  { icon: EnvelopeSimpleIcon, label: "Une action sur mes mails", text: "Lis mes mails des 7 derniers jours et crée une tâche pour chaque facture à payer." },
  { icon: FlowArrowIcon, label: "Un workflow", text: "Quand un mail est une facture, crée une tâche avec le fournisseur et le montant." },
] as const

const OPTION_LABEL: Record<PermissionOption, string> = { allow_once: "Autoriser une fois", allow_always: "Toujours autoriser", deny: "Refuser" }
const DECISION_LABEL: Record<string, string> = { allow_once: "autorisé une fois", allow_always: "toujours autorisé", deny: "refusé" }

/**
 * The Coordinator chat: a conversation with one agent that answers, and acts only through visible steps (tool calls,
 * permission cards, workflow proposals). Streamed text is never announced token by token: the conversation region has
 * no live region of its own, and one polite status line says when a turn starts, asks for something, and ends.
 */
export function CoordinatorChat() {
  const { chat, link, syncing, history, unreadableEvents, sending, sendError, notice, send, cancel, cancelling, resync } = useCoordinator()
  const { app } = useStore()
  const [text, setText] = useState("")
  const [error, setError] = useState("")
  const input = useRef<HTMLTextAreaElement>(null)
  const scroller = useRef<HTMLDivElement>(null)
  const pinned = useRef(true)
  const running = chat.running
  const turns = chat.items.filter((x): x is TurnItem => x.kind === "assistant")
  const last = turns[turns.length - 1]
  const empty = history.status !== "loading" && chat.items.length === 0

  // Follows the newest text while the owner is at the bottom; scrolling up to read stops it until they come back.
  useLayoutEffect(() => {
    const el = scroller.current
    if (el && pinned.current) el.scrollTop = el.scrollHeight
  }, [chat.items])

  const fill = (t: string) => { setText(t); setError(""); requestAnimationFrame(() => { input.current?.focus(); input.current?.setSelectionRange(t.length, t.length) }) }
  const submit = async () => {
    const t = text.trim()
    if (!t) { setError("Écrivez un message avant d’envoyer."); input.current?.focus(); return }
    if (sending || running?.certain) return
    setError("")
    pinned.current = true
    if (await send(t)) setText("")
  }

  const pendingPermission = last?.blocks.find((b): b is PermissionBlock => b.kind === "permission" && b.state === "pending")
  const status = !last ? "" : last.status === "running"
    ? pendingPermission ? `Autorisation demandée : ${pendingPermission.summary || pendingPermission.tool}` : "Le coordinateur répond…"
    : last.status === "failed" ? "Tour terminé en erreur" : "Réponse terminée"
  const noModel = app ? !app.model_configured : false

  return (
    <div className="mx-auto flex h-full min-h-0 w-full max-w-3xl flex-col px-3 pt-3 pb-3 @lg:px-5 @3xl:px-6 @3xl:pt-5">
      <header className="flex items-center gap-3 pb-3">
        <span aria-hidden className="grid size-9 shrink-0 place-items-center rounded-xl bg-nav/14 text-nav ring-1 ring-nav/20"><SparkleIcon weight="fill" className="size-5" /></span>
        <div className="flex min-w-0 flex-1 flex-col">
          <h1 className="m-0 font-heading text-lead font-semibold tracking-tight">Coordinateur</h1>
          <p className="m-0 truncate text-meta text-muted-foreground @max-lg:hidden">Répond, cherche et agit pour vous. Toute action sensible attend votre accord ici.</p>
        </div>
        <LinkBadge link={link} syncing={syncing} onRetry={() => void resync()} />
      </header>

      {noModel && <p role="alert" className="m-0 mb-2 flex items-start gap-2 rounded-md border border-destructive/50 bg-destructive/6 px-3 py-2 text-meta"><WarningIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-destructive" />Aucun modèle configuré : le coordinateur ne pourra pas répondre.</p>}

      <section ref={scroller} aria-label="Conversation avec le coordinateur" aria-busy={last?.status === "running"} tabIndex={0}
        onScroll={(e) => { const el = e.currentTarget; pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 96 }}
        className="relative -mx-1 flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto rounded-lg px-1 py-3 outline-none [mask-image:linear-gradient(to_bottom,transparent,black_0.75rem,black_calc(100%-0.75rem),transparent)] focus-visible:ring-2 focus-visible:ring-ring/50">
        {history.status === "loading" && chat.items.length === 0 ? <Loading rows={3} label="Lecture de la conversation" /> : <>
          {history.status === "error" && (
            <div role="alert" className="flex flex-col items-start gap-2 self-center rounded-md border border-destructive/50 bg-destructive/6 px-3 py-2 text-meta [overflow-wrap:anywhere]">
              <span className="flex items-start gap-2"><WarningIcon aria-hidden className="mt-0.5 size-3.5 shrink-0 text-destructive" />Historique illisible : {history.error} Les messages d’avant ne sont pas affichés.</span>
              <Button variant="outline" size="sm" onClick={() => void resync()}><ArrowClockwiseIcon aria-hidden />Relire</Button>
            </div>
          )}
          {(history.unreadable > 0 || unreadableEvents > 0) && (
            <p className="m-0 self-center text-meta text-muted-foreground">
              {history.unreadable > 0 && `${history.unreadable} élément${history.unreadable > 1 ? "s" : ""} de l’historique illisible${history.unreadable > 1 ? "s" : ""}, non affiché${history.unreadable > 1 ? "s" : ""}. `}
              {unreadableEvents > 0 && `${unreadableEvents} événement${unreadableEvents > 1 ? "s" : ""} du flux illisible${unreadableEvents > 1 ? "s" : ""}, ignoré${unreadableEvents > 1 ? "s" : ""}.`}
            </p>
          )}
          {empty ? <EmptyState onPick={fill} /> : chat.items.map((x) => x.kind === "owner" ? <OwnerBubble key={x.key} m={x} /> : <Turn key={x.key} t={x} />)}
        </>}
      </section>
      <p role="status" className="sr-only">{status}</p>

      <form className="mt-2 flex flex-col gap-1.5" noValidate onSubmit={(e) => { e.preventDefault(); void submit() }}>
        <Label htmlFor="coordinator-composer" className="sr-only">Message au coordinateur</Label>
        <div className={cn("flex items-end gap-1.5 rounded-2xl border bg-card p-1.5 shadow-xs transition-shadow focus-within:border-ring focus-within:ring-3 focus-within:ring-ring/30", error && "border-destructive")}>
          <Textarea id="coordinator-composer" ref={input} name="message" value={text} rows={1} enterKeyHint="send"
            aria-invalid={error ? true : undefined} aria-describedby={cn("coordinator-hint", (error || sendError) && "coordinator-error")}
            onChange={(e) => { setText(e.target.value); if (error) setError("") }}
            onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) { e.preventDefault(); void submit() } }}
            placeholder={running?.certain ? "Le coordinateur répond… vous pouvez préparer la suite" : "Écrivez au coordinateur…"}
            className="max-h-48 min-h-10 flex-1 resize-none border-0 bg-transparent px-2.5 py-2 text-body shadow-none focus-visible:ring-0 md:text-body dark:bg-transparent" />
          {running && (
            <Button type="button" variant="outline" onClick={() => void cancel()} disabled={cancelling} aria-label="Arrêter le tour en cours" className="h-10 shrink-0 gap-1.5 rounded-xl px-3">
              {cancelling ? <Spinner /> : <StopIcon aria-hidden weight="fill" className="text-destructive" />}<span aria-hidden>{cancelling ? "Arrêt…" : "Arrêter"}</span>
            </Button>
          )}
          {!running?.certain && (
            <Button type="submit" aria-label="Envoyer le message" disabled={sending || !text.trim()} className="size-10 shrink-0 rounded-xl p-0">
              {sending ? <Spinner /> : <PaperPlaneRightIcon aria-hidden weight="fill" />}
            </Button>
          )}
        </div>
        {(error || sendError) && <p id="coordinator-error" role="alert" className="m-0 px-1 text-meta text-destructive [overflow-wrap:anywhere]">{error || sendError}</p>}
        <StatusLine note={notice} className="px-1 text-meta" />
        <p id="coordinator-hint" className="m-0 px-1 text-meta text-muted-foreground">
          <span className="@max-xl:hidden">Entrée pour envoyer, Maj+Entrée pour aller à la ligne. </span>
          {running?.certain ? "Un tour est en cours : arrêtez-le ou attendez sa fin pour envoyer." : running ? "Un tour tourne peut-être encore sur le serveur ; l’envoi vous le dira." : "Rien n’est fait sans trace : chaque action apparaît dans la conversation."}
        </p>
      </form>
    </div>
  )
}

function LinkBadge({ link, syncing, onRetry }: { link: Link; syncing: boolean; onRetry: () => void }) {
  if (syncing && link !== "closed") return <Pill tone="muted" icon={<Spinner className="size-3" />}>Synchronisation…</Pill>
  if (link === "open") return <Pill tone="ok" className="gap-1.5"><span aria-hidden className="size-1.5 rounded-full bg-ok" />En direct</Pill>
  if (link === "closed") return (
    <span className="flex items-center gap-1.5">
      <Pill tone="bad" icon={<WifiSlashIcon aria-hidden className="size-3.5" />}>Flux coupé</Pill>
      <Button variant="outline" size="sm" onClick={onRetry}><ArrowClockwiseIcon aria-hidden />Reconnecter</Button>
    </span>
  )
  return <Pill tone={link === "reconnecting" ? "warn" : "muted"} icon={<Spinner className="size-3" />}>{link === "reconnecting" ? "Reconnexion…" : "Connexion…"}</Pill>
}

function EmptyState({ onPick }: { onPick: (t: string) => void }) {
  return (
    <div className="m-auto flex w-full max-w-2xl flex-col items-center gap-4 py-4 text-center @lg:gap-5 @lg:py-6">
      <span aria-hidden className="coord-emblem grid size-14 @max-lg:hidden place-items-center rounded-2xl bg-nav/12 text-nav"><SparkleIcon weight="fill" className="size-7" /></span>
      <div className="flex flex-col gap-1.5">
        <h2 className="m-0 font-heading text-title font-semibold tracking-tight">Que puis-je faire pour vous ?</h2>
        <p className="m-0 max-w-md text-muted-foreground">Posez une question, demandez une action sur vos mails, ou décrivez un workflow. Avant chaque action sensible, je vous demande ici.</p>
      </div>
      <ul className="m-0 grid w-full list-none grid-cols-1 gap-2 p-0 text-left @2xl:grid-cols-3">
        {EXAMPLES.map((ex) => (
          <li key={ex.label} className="flex">
            <button type="button" onClick={() => onPick(ex.text)}
              className="group flex w-full flex-col gap-1.5 rounded-xl border bg-card px-3.5 py-3 text-left transition-colors hover:border-foreground/20 hover:bg-muted/50 focus-visible:outline-none focus-visible:ring-3 focus-visible:ring-ring/40">
              <span className="flex items-center gap-2 text-meta font-medium text-accent-text"><ex.icon aria-hidden className="size-4" />{ex.label}</span>
              <span className="text-body leading-snug">{ex.text}</span>
            </button>
          </li>
        ))}
      </ul>
      <p className="m-0 text-meta text-muted-foreground">Un exemple remplit le champ ; rien n’est envoyé avant Entrée.</p>
    </div>
  )
}

function OwnerBubble({ m }: { m: OwnerItem }) {
  const at = stamp(m.at)
  return (
    <div className="coord-in flex max-w-[min(86%,36rem)] flex-col items-end gap-1 self-end">
      <div className="rounded-2xl rounded-br-md bg-tint px-3.5 py-2.5 whitespace-pre-wrap [overflow-wrap:anywhere]">{m.text}</div>
      <span className="text-meta text-muted-foreground">
        <span className="sr-only">Vous</span>
        {m.status === "sending" ? "Envoi…" : at ? <time dateTime={at.iso}>{at.label}</time> : null}
      </span>
      {m.status === "unknown" && (
        <p className="m-0 flex items-start gap-1.5 text-right text-meta text-warn [overflow-wrap:anywhere]"><QuestionIcon aria-hidden className="mt-0.5 size-3.5 shrink-0" /><span>Statut inconnu : ce message a pu être reçu ou non. {m.note}</span></p>
      )}
    </div>
  )
}

function Turn({ t }: { t: TurnItem }) {
  const at = stamp(t.at)
  const live = t.status === "running"
  const lastText = [...t.blocks].reverse().find((b) => b.kind === "text")
  return (
    <article aria-label="Réponse du coordinateur" className="coord-in grid grid-cols-[1.75rem_minmax(0,1fr)] gap-x-3">
      <span aria-hidden className="mt-0.5 grid size-7 place-items-center rounded-lg bg-nav/14 text-nav"><SparkleIcon weight="fill" className="size-4" /></span>
      <div className="flex min-w-0 flex-col gap-2.5">
        <span className="flex items-center gap-1.5 text-meta text-muted-foreground">
          <span className="font-medium text-foreground">Coordinateur</span>
          {at && <>· <time dateTime={at.iso}>{at.label}</time></>}
          {live && !t.stopping && <span className="ml-1 inline-flex items-center gap-1"><span className="coord-pulse size-1.5 rounded-full bg-ok" aria-hidden />en cours</span>}
        </span>
        {t.blocks.map((b, i) => <BlockView key={blockKey(b, i)} b={b} live={live} streaming={live && b === lastText && i === t.blocks.length - 1} />)}
        {live && !hasOutput(t) && <p className="shimmer m-0">Réfléchit…</p>}
        {t.stopping && live && <p className="m-0 flex items-center gap-1.5 text-meta text-muted-foreground"><Spinner className="size-3.5" />Arrêt demandé, en attente du serveur…</p>}
        {t.status === "failed" && (
          <p className="m-0 flex items-start gap-1.5 rounded-md bg-destructive/8 px-3 py-2 text-meta text-destructive [overflow-wrap:anywhere]">
            <WarningCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0" /><span>Tour interrompu : {t.error ?? "le serveur n’a pas donné de raison."}</span>
          </p>
        )}
        {t.partial && (
          <p className="m-0 text-meta text-muted-foreground">
            {live ? "Une partie de ce tour a pu manquer (connexion coupée, ou ouverte en cours de route). Il sera relu depuis l’historique à sa fin."
              : "Une partie de ce tour a pu manquer : l’historique n’a pas pu le compléter."}
          </p>
        )}
      </div>
    </article>
  )
}

const blockKey = (b: Block, i: number) => b.kind === "tool" ? `t:${b.call_id}` : b.kind === "permission" ? `p:${b.request_id}` : b.kind === "proposal" ? `w:${b.proposal_id}` : `x:${i}`

function BlockView({ b, streaming, live }: { b: Block; streaming: boolean; live: boolean }) {
  switch (b.kind) {
    case "text": return <Markdown text={b.text} className={cn("coord-md leading-relaxed [overflow-wrap:anywhere]", streaming && "coord-streaming")} />
    case "tool": return <ToolCall b={b} />
    case "permission": return <PermissionCard b={b} turnLive={live} />
    case "proposal": return <ProposalCard b={b} />
  }
}

const TOOL_STATE: Record<ToolBlock["state"], { label: string; tone: "muted" | "ok" | "bad" | "warn" }> = {
  running: { label: "En cours", tone: "muted" }, ok: { label: "Terminé", tone: "ok" }, error: { label: "Échec", tone: "bad" }, unfinished: { label: "Fin inconnue", tone: "warn" },
}

/** A tool call, folded to one line: what ran, why, and how it ended; arguments and output one click away. */
function ToolCall({ b }: { b: ToolBlock }) {
  const s = TOOL_STATE[b.state]
  const icon = b.state === "running" ? <Spinner className="size-4 text-muted-foreground" />
    : b.state === "ok" ? <CheckCircleIcon aria-hidden weight="fill" className="size-4 text-ok" />
      : b.state === "error" ? <WarningCircleIcon aria-hidden weight="fill" className="size-4 text-destructive" />
        : <QuestionIcon aria-hidden className="size-4 text-warn" />
  const hasBody = b.result || b.excerpt || b.args !== undefined
  return (
    <details className={cn("group rounded-lg border bg-card/70 text-meta", b.state === "error" && "border-destructive/40 bg-destructive/4")}>
      <summary className="flex min-h-10 cursor-pointer list-none items-center gap-2 rounded-lg px-3 py-1.5 hover:bg-muted/50 [&::-webkit-details-marker]:hidden">
        {icon}
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="flex min-w-0 flex-col gap-0.5 @lg:flex-row @lg:items-baseline @lg:gap-2">
            <span className="shrink-0 font-mono text-foreground">{b.name || "outil inconnu"}</span>
            <span className="min-w-0 truncate text-muted-foreground">{b.summary}</span>
          </span>
          {/* A failure is read without unfolding: its reason sits on the folded line. */}
          {b.state === "error" && b.result && <span className="min-w-0 text-destructive [overflow-wrap:anywhere]">{b.result}</span>}
        </span>
        <Pill tone={s.tone}>{s.label}</Pill>
        <CaretDownIcon aria-hidden className="size-3.5 shrink-0 text-muted-foreground transition-transform group-open:rotate-180 motion-reduce:transition-none" />
      </summary>
      <div className="flex flex-col gap-2 border-t px-3 py-2.5">
        {b.result && <p className={cn("m-0 [overflow-wrap:anywhere]", b.state === "error" && "text-destructive")}><span className="text-muted-foreground">Résultat : </span>{b.result}</p>}
        {b.excerpt && (
          <figure className="m-0 flex flex-col gap-1">
            <figcaption className="text-muted-foreground">Extrait de la sortie</figcaption>
            <pre className="m-0 max-h-56 overflow-auto rounded-md bg-code p-2.5 font-mono whitespace-pre-wrap text-code-foreground [overflow-wrap:anywhere]">{b.excerpt}</pre>
          </figure>
        )}
        {b.args !== undefined && (
          <More label="Arguments envoyés à l’outil">
            <pre className="m-0 max-h-56 overflow-auto rounded-md bg-code p-2.5 font-mono whitespace-pre-wrap text-code-foreground [overflow-wrap:anywhere]">{pretty(b.args)}</pre>
          </More>
        )}
        {!hasBody && <p className="m-0 text-muted-foreground">{b.state === "running" ? "En attente du résultat." : "Aucun détail transmis."}</p>}
      </div>
    </details>
  )
}

/**
 * A permission the coordinator asks for. Buttons live only while the request is pending and nothing is on its way; a
 * 204 says the server took the choice, and the card says "decided" only when permission.resolved confirms it.
 */
function PermissionCard({ b, turnLive }: { b: PermissionBlock; turnLive: boolean }) {
  const { decide } = useCoordinator()
  const status = useRef<HTMLDivElement>(null)
  const prev = useRef(b.state)
  useEffect(() => {
    // The buttons vanish once the choice is sent: focus moves to what the card now says, not to the page's start.
    if (prev.current === "sending" && b.state !== "sending" && b.state !== "pending") status.current?.focus()
    prev.current = b.state
  }, [b.state])
  const title = b.summary || (b.tool ? `Utiliser l’outil « ${b.tool} »` : "Action à autoriser")
  const live = b.state === "pending" || b.state === "sending"
  const titleId = `perm-${b.request_id}`
  return (
    <article aria-labelledby={titleId} className={cn("flex flex-col gap-3 rounded-xl border p-4", live ? "border-warn/55 bg-warn/6 shadow-xs" : "bg-card")}>
      <div className="flex flex-wrap items-center gap-2">
        <ShieldWarningIcon aria-hidden weight="fill" className={cn("size-5", live ? "text-warn" : "text-muted-foreground")} />
        <Pill tone={live ? "warn" : b.state === "resolved" ? "muted" : "warn"}>{live ? "Autorisation demandée" : b.state === "resolved" ? "Autorisation" : "Autorisation sans réponse confirmée"}</Pill>
        {b.tool && <code className="rounded bg-muted px-1.5 font-mono text-meta text-muted-foreground">{b.tool}</code>}
      </div>
      <h3 id={titleId} className="m-0 text-lead font-semibold leading-snug [overflow-wrap:anywhere]">{title}</h3>
      <PermissionDetailView b={b} />
      {live ? (
        b.options.length ? (
          <>
            <div className="grid grid-cols-1 gap-2 @md:flex @md:flex-wrap">
              {b.options.map((o) => (
                <Button key={o} variant={o === "allow_once" ? "default" : o === "deny" ? "destructive" : "outline"} disabled={b.state !== "pending"}
                  onClick={() => void decide(b.request_id, o)} aria-label={`${OPTION_LABEL[o]} : ${title}`} className="min-h-10 pointer-coarse:min-h-11">
                  {b.state === "sending" && b.chosen === o && <Spinner />}{OPTION_LABEL[o]}
                </Button>
              ))}
            </div>
            <ul className="m-0 flex list-none flex-col gap-0.5 p-0 text-meta text-muted-foreground">
              {b.options.includes("allow_once") && <li><strong className="font-medium text-foreground">Une fois</strong> : seulement pour cette demande.</li>}
              {b.options.includes("allow_always") && <li><strong className="font-medium text-foreground">Toujours</strong> : le serveur retient ce choix pour {b.tool ? <>l’outil <code className="font-mono">{b.tool}</code></> : "cet outil"} et ne redemandera plus.</li>}
              {b.options.includes("deny") && <li><strong className="font-medium text-foreground">Refuser</strong> : l’action n’est pas faite ; le coordinateur en est informé.</li>}
            </ul>
            {b.state === "sending" && <p className="m-0 text-meta text-muted-foreground">Envoi de votre choix…</p>}
            {b.error && <p role="alert" className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">{b.error}</p>}
          </>
        ) : <p className="m-0 text-meta text-destructive">Aucune option reconnue dans cette demande : impossible d’y répondre d’ici. Rien n’est autorisé.</p>
      ) : (
        <div ref={status} tabIndex={-1} role="status" className="flex flex-col gap-1 rounded-md bg-muted/60 px-3 py-2 text-meta outline-none focus-visible:ring-2 focus-visible:ring-ring [overflow-wrap:anywhere]">
          {b.state === "submitted" && (turnLive
            ? <span className="flex items-start gap-1.5"><Spinner className="mt-0.5 size-3.5 shrink-0" /><span>Choix envoyé : « {OPTION_LABEL[b.chosen!]} ». En attente de la confirmation du serveur.</span></span>
            : <span className="flex items-start gap-1.5 text-warn"><QuestionIcon aria-hidden className="mt-0.5 size-4 shrink-0" /><span>Choix « {OPTION_LABEL[b.chosen!]} » reçu par le serveur, mais le tour s’est terminé sans confirmer la décision.</span></span>)}
          {b.state === "resolved" && (
            <span className="flex items-start gap-1.5 font-medium">
              {b.decision === "deny" ? <WarningCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-muted-foreground" /> : <CheckCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-ok" />}
              Décision enregistrée : {DECISION_LABEL[b.decision ?? ""] ?? `« ${b.decision} »`}.
            </span>
          )}
          {b.state === "unknown" && <span className="flex items-start gap-1.5 text-warn"><QuestionIcon aria-hidden className="mt-0.5 size-4 shrink-0" /><span>Choix « {OPTION_LABEL[b.chosen!]} » : résultat inconnu. {b.error} Il n’est pas renvoyé automatiquement ; la carte se mettra à jour si le serveur le confirme.</span></span>}
          {b.state === "closed" && <span>{b.error ?? "Aucune décision enregistrée : cette demande n’est plus active. Rien n’a été autorisé depuis cette page."}</span>}
        </div>
      )}
    </article>
  )
}

const STATUS_LABEL: Record<ProposalBlock["status"], { label: string; tone: "accent" | "ok" | "muted" | "warn" }> = {
  pending: { label: "Changement à approuver", tone: "accent" }, approved: { label: "Approuvée", tone: "ok" },
  refused: { label: "Refusée", tone: "muted" }, superseded: { label: "Remplacée", tone: "muted" }, unknown: { label: "Statut inconnu", tone: "warn" },
}

/**
 * A workflow proposal: the exact rule, its errors and its status as the server keeps it. Approve shows only on a
 * pending proposal with a readable workflow and no error; refuse on any pending one. A decision is sent once; a lost
 * answer is never resent, and the status is read again from the server.
 */
function ProposalCard({ b }: { b: ProposalBlock }) {
  const { proposalOps, decideProposal } = useCoordinator()
  const op = proposalOps[b.proposal_id]
  const sendingNow = op?.state === "sending"
  const live = b.status === "pending" && op?.state !== "unknown"
  const canApprove = approvable(b)
  const title = b.workflow?.name ? String(b.workflow.name) : "Proposition sans workflow lisible"
  const s = STATUS_LABEL[b.status]
  const titleId = `prop-${b.proposal_id}`
  const status = useRef<HTMLParagraphElement>(null)
  const prev = useRef(b.status)
  useEffect(() => {
    // After this tab's decision the buttons go away: focus moves to the line that says what was recorded.
    if (prev.current === "pending" && b.status !== "pending") status.current?.focus()
    prev.current = b.status
  }, [b.status])
  return (
    <article aria-labelledby={titleId} className={cn("flex flex-col gap-3 rounded-xl border bg-card p-4", live && "border-foreground/15 shadow-xs", live && !canApprove && "border-destructive/40")}>
      <div className="flex flex-wrap items-center gap-2">
        <FlowArrowIcon aria-hidden className="size-5 text-accent-text" />
        <Pill tone={s.tone}>{s.label}</Pill>
        {op?.state === "unknown" && <Pill tone="warn">Résultat inconnu</Pill>}
      </div>
      <h3 id={titleId} className="m-0 text-lead font-semibold leading-snug [overflow-wrap:anywhere]">{title}</h3>
      {b.explanation && <p className="m-0 text-muted-foreground [overflow-wrap:anywhere]">{b.explanation}</p>}
      {b.errors.length > 0 && (
        <div className="flex flex-col gap-1 rounded-md border border-destructive/50 bg-destructive/6 px-3 py-2">
          <p className="m-0 flex items-center gap-1.5 font-medium text-destructive"><WarningIcon aria-hidden className="size-4" />{plural(b.errors.length, "erreur")} : approbation impossible</p>
          <ul className="m-0 flex flex-col gap-0.5 pl-5 text-meta [overflow-wrap:anywhere]">{b.errors.map((e, i) => <li key={i}>{e}</li>)}</ul>
        </div>
      )}
      {b.workflow ? (
        <>
          <RuleSentence workflow={b.workflow} />
          <More label={`Détails : règle exacte · ${plural(Array.isArray(b.workflow.steps) ? b.workflow.steps.length : 0, "étape")}`}>
            <div className="rounded-lg border bg-background p-3 text-body text-foreground">
              <WorkflowSteps workflow={b.workflow} />
              <p className="mt-2 text-meta text-muted-foreground">Proposition n° <span className="font-mono">{b.proposal_id}</span> pour le serveur.</p>
            </div>
          </More>
        </>
      ) : <p className="m-0 text-muted-foreground">Le serveur n’a pas transmis de workflow lisible : cette proposition ne peut pas être approuvée d’ici.</p>}
      {live ? (
        <>
          <div className="grid grid-cols-1 gap-2 @md:flex @md:flex-wrap">
            <Button onClick={() => void decideProposal(b.proposal_id, true)} disabled={!canApprove || sendingNow} aria-label={`Approuver : ${title}`} className="min-h-10 pointer-coarse:min-h-11">
              {sendingNow && op.approve ? <Spinner /> : <CheckCircleIcon aria-hidden />}{sendingNow && op.approve ? "Envoi…" : "Approuver"}
            </Button>
            <Button variant="outline" onClick={() => void decideProposal(b.proposal_id, false)} disabled={sendingNow} aria-label={`Refuser : ${title}`} className="min-h-10 pointer-coarse:min-h-11">
              {sendingNow && !op.approve ? <Spinner /> : <XCircleIcon aria-hidden />}{sendingNow && !op.approve ? "Envoi…" : "Refuser"}
            </Button>
          </div>
          {op?.state === "failed" && <p role="alert" className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">{op.note}</p>}
          <p className="m-0 text-meta text-muted-foreground">{canApprove ? "Approuver active cette règle et l’enregistre, à la place de celle du même type. Ses outils sont simulés : rien n’est envoyé ni payé." : "Seul le refus est possible : la proposition n’est pas complète ou contient des erreurs."}</p>
        </>
      ) : (
        <p ref={status} tabIndex={-1} role="status" className="m-0 flex items-start gap-1.5 rounded-md bg-muted/60 px-3 py-2 text-meta outline-none focus-visible:ring-2 focus-visible:ring-ring [overflow-wrap:anywhere]">
          {op?.state === "unknown" ? <><QuestionIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-warn" /><span>{op.note}</span></>
            : b.status === "approved" ? <><CheckCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-ok" /><span>Approuvée : la règle est active. Voir les <a className="text-accent-text underline underline-offset-4" href="#workflows">workflows</a>.</span></>
              : b.status === "refused" ? <><XCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-muted-foreground" /><span>Refusée : rien n’a changé dans les règles actives.</span></>
                : b.status === "superseded" ? <span>Remplacée par une proposition plus récente : elle ne peut plus être approuvée.</span>
                  : <span>Statut « inconnu » pour cette page : aucune action possible d’ici.</span>}
        </p>
      )}
    </article>
  )
}

const MODE_LABEL = { read: "Lecture", write: "Écriture" } as const

/** What the permission is about: a file and its access mode for file.access, else the text or JSON the server sent. */
function PermissionDetailView({ b }: { b: PermissionBlock }) {
  const d = b.detail
  switch (d.kind) {
    case "none": return null
    case "file": return (
      <div className={cn("flex flex-col gap-1.5 rounded-md border bg-background/80 px-3 py-2", d.mode === "write" && "border-destructive/40")}>
        <span className="flex flex-wrap items-center gap-2 text-meta">
          {d.mode === "write" ? <PencilSimpleIcon aria-hidden className="size-4 text-destructive" /> : <FileTextIcon aria-hidden className="size-4 text-muted-foreground" />}
          <Pill tone={d.mode === "write" ? "bad" : "muted"}>{MODE_LABEL[d.mode]}</Pill>
          <span className="text-muted-foreground">{d.mode === "write" ? "le fichier peut être créé ou modifié" : "le contenu du fichier est lu, rien n’est modifié"}</span>
        </span>
        <code className="block font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{d.path}</code>
      </div>
    )
    case "text": return <p className="m-0 rounded-md border bg-background/80 px-3 py-2 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{d.text}</p>
    case "json": return <pre className="m-0 max-h-56 overflow-auto rounded-md border bg-background/80 px-3 py-2 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{pretty(d.value)}</pre>
  }
}
