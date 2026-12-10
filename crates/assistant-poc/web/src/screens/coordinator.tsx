import { createContext, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react"
import {
  ArrowClockwiseIcon, CaretDownIcon, PlusIcon, ChatCircleTextIcon, CheckCircleIcon, EnvelopeSimpleIcon, FilePlusIcon, FlowArrowIcon, PaperPlaneRightIcon,
  PencilSimpleIcon, QuestionIcon, ShieldWarningIcon, SparkleIcon, StopIcon, TerminalIcon, WarningCircleIcon, WarningIcon, WifiSlashIcon, XCircleIcon,
} from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Textarea } from "@/components/ui/textarea"
import { Label } from "@/components/ui/label"
import { Markdown } from "../lib/markdown"
import { useStore } from "../store"
import { Loading, More, Pill, RuleSentence, Spinner, StatusLine, WorkflowSteps, plural, pretty } from "../ui"
import type { Note } from "../store"
import { HttpError, permissionAnswerError, withnav, type PermissionDecision } from "../withnav/client"
import type { Connection } from "../withnav/connection"
import type { NewResult } from "../withnav/bootstrap"
import { approvable, decideProposal, proposalOf, replacedCalls, type ProposalStatus, type ToolProposal } from "../withnav/proposal"
import type { Workflow } from "../api"
import { openPermissions, type Item, type Permission, type SessionView, type ToolCall, type Turn } from "../withnav/reducer"
import { alwaysFr, argList, describeTool, isFileTool, isKnownTool, parseToolName, permissionSentence, reasonFr, type Lookup } from "../withnav/toolLabel"
import { useSessionStream, type StreamStatus } from "../withnav/useSessionStream"

/**
 * The one column the header, the conversation and the composer share, so their left and right edges line up: the
 * panel's width less 32 px on each side (16 px on a narrow phone), at most 1200 px of content, centred.
 */
export const CHAT_COLUMN = "mx-auto w-full max-w-[calc(1200px+4rem)] px-4 @lg:px-8"

/** Three starting points, one per kind of request; a click fills the composer, sending stays the owner's act. */
export const EXAMPLES = [
  { icon: ChatCircleTextIcon, label: "Une question", text: "Qu’est-ce que tu peux faire pour moi, et qu’est-ce que tu ne fais jamais sans me demander ?" },
  { icon: EnvelopeSimpleIcon, label: "Une action sur mes mails", text: "Lis mes mails des 7 derniers jours et crée une tâche pour chaque facture à payer." },
  { icon: FlowArrowIcon, label: "Un workflow", text: "Quand un mail est une facture, crée une tâche avec le fournisseur et le montant." },
] as const

/** A message this tab sent and the stream has not shown yet: removed when its message.received arrives. */
type Outgoing = { key: number; text: string; status: "sending" | "unknown"; note: string; seen: number }

const countOwner = (view: SessionView, text: string) => view.items.filter((i) => i.kind === "captain" && i.text === text).length

/**
 * The Coordinator chat over a WithNav session: the session's event stream, projected by the reducer copied from
 * webui, rendered in the prototype's Moss look. Streamed text is never announced token by token: the conversation
 * region is not a live region, one polite status line says when a turn runs, asks for something, and ends.
 */
export function CoordinatorChat({ connection, onRepair, stopped, onNew, onReopen }: {
  connection: Connection; onRepair?: () => void; stopped?: boolean
  /** Creates a new coordinator conversation and switches to it; absent when the page can't (dev mock, unknown workspace). */
  onNew?: () => Promise<NewResult>
  onReopen?: () => void
}) {
  const { view, status, error, errorStatus, reconnect } = useSessionStream(connection)
  const refused = errorStatus === 401 || errorStatus === 403
  const { app } = useStore()
  const [text, setText] = useState("")
  const [formError, setFormError] = useState("")
  const [sending, setSending] = useState(false)
  const [outgoing, setOutgoing] = useState<Outgoing[]>([])
  const [notice, setNotice] = useState<Note | null>(null)
  const [stopping, setStopping] = useState(false)
  const seq = useRef(0)
  const input = useRef<HTMLTextAreaElement>(null)
  // The whole main panel scrolls (its scrollbar at the panel's right edge); this chat only follows it.
  const root = useRef<HTMLDivElement>(null)
  const pinned = useRef(true)
  const panel = () => root.current?.closest("main") ?? null
  const running = view.activity === "running"
  const waiting = openPermissions(view)
  const replaying = status === "connecting" && view.lastSeq === null
  const replaced = useMemo(() => replacedCalls(orderedCalls(view)), [view.items, view.tools])
  const [creating, setCreating] = useState(false)
  const [newIssue, setNewIssue] = useState<{ kind: "rejected" | "unknown"; message: string } | null>(null)
  const creatingRef = useRef(false)
  // A running turn, a permission waiting for an answer, or a message on its way would be left behind: the button waits.
  const blocked = running || waiting.length > 0 || sending || outgoing.some((o) => o.status === "sending")
  const startNew = async () => {
    if (!onNew || creatingRef.current || blocked) return
    creatingRef.current = true
    setCreating(true)
    setNewIssue(null)
    const r = await onNew()
    creatingRef.current = false
    setCreating(false)
    if (r.kind !== "ok") setNewIssue(r)
  }

  // A sent message leaves the "outgoing" list once the stream shows it as the owner's message.
  useEffect(() => {
    setOutgoing((list) => {
      const next = list.filter((o) => countOwner(view, o.text) <= o.seen)
      return next.length === list.length ? list : next
    })
  }, [view])
  useEffect(() => { if (!running) setStopping(false) }, [running])
  useLayoutEffect(() => {
    const el = panel()
    if (el && pinned.current) el.scrollTop = el.scrollHeight
  }, [view, outgoing])
  // Follows the newest content while the owner is at the bottom; scrolling up to read stops it until they come back.
  useEffect(() => {
    const el = panel()
    if (!el) return
    const onScroll = () => { pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 96 }
    el.addEventListener("scroll", onScroll, { passive: true })
    // The app scrolls a newly opened screen to its top after this mounts; the chat opens on its latest message instead.
    const frame = requestAnimationFrame(() => { el.scrollTop = el.scrollHeight })
    // Content also grows without a new event (fonts, an unfolded block, the composer growing): stay at the bottom then too.
    const grow = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => { if (pinned.current) el.scrollTop = el.scrollHeight })
    if (grow && root.current) grow.observe(root.current)
    return () => { el.removeEventListener("scroll", onScroll); cancelAnimationFrame(frame); grow?.disconnect() }
  }, [])

  const fill = (t: string) => { setText(t); setFormError(""); requestAnimationFrame(() => { input.current?.focus(); input.current?.setSelectionRange(t.length, t.length) }) }
  const submit = async () => {
    const t = text.trim()
    if (!t) { setFormError("Écrivez un message avant d’envoyer."); input.current?.focus(); return }
    if (sending) return
    setFormError("")
    setSending(true)
    pinned.current = true
    const key = ++seq.current
    setOutgoing((l) => [...l, { key, text: t, status: "sending", note: "", seen: countOwner(view, t) }])
    try {
      const r = await withnav.send(connection, t)
      setText("")
      if (r?.accepted === false) setNotice({ tone: "bad", text: `Le serveur n’a pas accepté le message${r.notice ? ` : ${r.notice}` : "."}` })
      else if (r?.notice) setNotice({ tone: "muted", text: r.notice })
    } catch (e) {
      if (e instanceof HttpError && e.status === 0) {
        // No complete answer: the message may be in the session. It is never resent on its own; the stream will show it if it arrived.
        setText("")
        setOutgoing((l) => l.map((o) => (o.key === key ? { ...o, status: "unknown", note: e.message } : o)))
      } else {
        setOutgoing((l) => l.filter((o) => o.key !== key))
        setFormError(`Message non envoyé : ${e instanceof Error ? e.message : String(e)} Votre message est resté dans le champ.`)
      }
    } finally { setSending(false) }
  }
  const stop = async () => {
    if (stopping) return
    setStopping(true)
    try {
      await withnav.stop(connection)
      setNotice({ tone: "muted", text: "Arrêt demandé. Le tour s’affichera arrêté quand le serveur le confirmera." })
    } catch (e) {
      setStopping(false)
      setNotice({ tone: "bad", text: e instanceof HttpError && e.status === 0 ? `Arrêt : résultat inconnu. ${e.message}` : `Arrêt refusé : ${e instanceof Error ? e.message : String(e)}` })
    }
  }

  const status_ = waiting.length ? `Autorisation demandée : ${waiting[0].tool}` : running ? "Le coordinateur répond…" : view.items.some((i) => i.kind === "turn") ? "Réponse terminée" : ""
  const noModel = app ? !app.model_configured : false
  const empty = !replaying && view.items.length === 0 && outgoing.length === 0

  return (
    <div ref={root} className="flex min-h-full shrink-0 flex-col">
      <div className="sticky top-0 z-10 bg-background">
      <header className={cn(CHAT_COLUMN, "flex items-center gap-3 py-3")}>
        <span aria-hidden className="grid size-9 shrink-0 place-items-center rounded-xl bg-nav/14 text-nav ring-1 ring-nav/20"><SparkleIcon weight="fill" className="size-5" /></span>
        <div className="flex min-w-0 flex-1 flex-col">
          <h1 className="m-0 font-heading text-lead font-semibold tracking-tight">Coordinateur</h1>
          <p className="m-0 truncate text-meta text-muted-foreground @max-lg:hidden">Répond, cherche et agit pour vous. Toute action sensible attend votre accord ici.</p>
        </div>
        {onNew && <NewButton creating={creating} blocked={blocked} onStart={() => void startNew()} />}
        <LinkBadge status={status} onRetry={refused && onRepair ? onRepair : reconnect} retryLabel={refused && onRepair ? "Appairer de nouveau" : "Reconnecter"} />
      </header>
      </div>
      <div className={CHAT_COLUMN}>
      {newIssue && (
        <div role="alert" className={cn("m-0 mb-2 flex flex-wrap items-center gap-2 rounded-md border px-3 py-2 text-meta [overflow-wrap:anywhere]", newIssue.kind === "unknown" ? "border-warn/50 bg-warn/8" : "border-destructive/50 bg-destructive/6")}>
          {newIssue.kind === "unknown" ? <QuestionIcon aria-hidden className="size-4 shrink-0 text-warn" /> : <WarningIcon aria-hidden className="size-4 shrink-0 text-destructive" />}
          <span className="min-w-0 flex-1">{newIssue.kind === "unknown"
            ? <>Nouvelle conversation : résultat inconnu. {newIssue.message} Elle n’est pas recréée automatiquement ; cette conversation reste affichée.</>
            : <>Nouvelle conversation non créée : {newIssue.message} Cette conversation reste affichée.</>}</span>
          {newIssue.kind === "unknown" && onReopen && <Button variant="outline" size="sm" onClick={onReopen}><ArrowClockwiseIcon aria-hidden />Ouvrir la plus récente</Button>}
        </div>
      )}
      {noModel && <p role="alert" className="m-0 mb-2 flex items-start gap-2 rounded-md border border-destructive/50 bg-destructive/6 px-3 py-2 text-meta"><WarningIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-destructive" />Aucun modèle configuré pour le prototype.</p>}
      {stopped && view.activity !== "running" && <p className="m-0 mb-2 rounded-md border bg-muted/60 px-3 py-2 text-meta text-muted-foreground">Conversation arrêtée sur le serveur : son historique est affiché. Un nouveau message sera refusé tant que le serveur ne l’a pas rouverte.</p>}
      {error && <p role="alert" className="m-0 mb-2 flex items-start gap-2 rounded-md border border-destructive/50 bg-destructive/6 px-3 py-2 text-meta [overflow-wrap:anywhere]"><WifiSlashIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-destructive" />{error}</p>}

      </div>
      <section aria-label="Conversation avec le coordinateur" aria-busy={running}
        className={cn(CHAT_COLUMN, "flex flex-1 flex-col gap-5 py-3")}>
        {replaying ? <Loading rows={3} label="Lecture de la conversation" />
          : empty ? <EmptyState onPick={fill} />
            : <>
              <ReplacedCtx.Provider value={replaced}>
                {view.items.map((item) => <ItemView key={item.key} item={item} view={view} connection={connection} />)}
              </ReplacedCtx.Provider>
              {outgoing.map((o) => <OwnerBubble key={`o${o.key}`} text={o.text} pending={o.status} note={o.note} />)}
            </>}
      </section>
      <p role="status" className="sr-only">{status_}</p>

      <div className="sticky bottom-0 z-10 bg-background">
      <form className={cn(CHAT_COLUMN, "flex flex-col gap-1.5 pt-2 pb-3")} noValidate onSubmit={(e) => { e.preventDefault(); void submit() }}>
        <Label htmlFor="coordinator-composer" className="sr-only">Message au coordinateur</Label>
        <div className={cn("flex items-end gap-1.5 rounded-2xl border bg-card p-1.5 shadow-xs transition-shadow focus-within:border-ring focus-within:ring-3 focus-within:ring-ring/30", formError && "border-destructive")}>
          <Textarea id="coordinator-composer" ref={input} name="message" value={text} rows={1} enterKeyHint="send"
            aria-invalid={formError ? true : undefined} aria-describedby={cn("coordinator-hint", formError && "coordinator-error")}
            onChange={(e) => { setText(e.target.value); if (formError) setFormError("") }}
            onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) { e.preventDefault(); void submit() } }}
            placeholder={running ? "Le coordinateur répond… votre message attendra la fin du tour" : "Écrivez au coordinateur…"}
            className="max-h-48 min-h-10 flex-1 resize-none border-0 bg-transparent px-2.5 py-2 text-body shadow-none focus-visible:ring-0 md:text-body dark:bg-transparent" />
          {running && (
            <Button type="button" variant="outline" onClick={() => void stop()} disabled={stopping} aria-label="Arrêter le tour en cours" className="h-10 shrink-0 gap-1.5 rounded-xl px-3">
              {stopping ? <Spinner /> : <StopIcon aria-hidden weight="fill" className="text-destructive" />}<span aria-hidden>{stopping ? "Arrêt…" : "Arrêter"}</span>
            </Button>
          )}
          <Button type="submit" aria-label="Envoyer le message" disabled={sending || !text.trim()} className="size-10 shrink-0 rounded-xl p-0">
            {sending ? <Spinner /> : <PaperPlaneRightIcon aria-hidden weight="fill" />}
          </Button>
        </div>
        {formError && <p id="coordinator-error" role="alert" className="m-0 px-1 text-meta text-destructive [overflow-wrap:anywhere]">{formError}</p>}
        <StatusLine note={notice} className="px-1 text-meta" />
        <p id="coordinator-hint" className="m-0 px-1 text-meta text-muted-foreground">
          <span className="@max-xl:hidden">Entrée pour envoyer, Maj+Entrée pour aller à la ligne. </span>
          {running ? "Un message envoyé maintenant sera traité au tour suivant." : "Rien n’est fait sans trace : chaque action apparaît dans la conversation."}
        </p>
      </form>
      </div>
    </div>
  )
}

const NEW_BLOCKED = "Disponible quand le tour en cours est fini et qu’aucune autorisation n’attend."

/**
 * "Nouvelle conversation". While blocked it stays focusable (aria-disabled, not disabled), so its reason can be read: a
 * short tooltip shows on hover, keyboard focus or a tap, closes on Escape or when pointer and focus leave, and is the
 * button's description for screen readers. A blocked click, Enter or Space does nothing.
 */
function NewButton({ creating, blocked, onStart }: { creating: boolean; blocked: boolean; onStart: () => void }) {
  const [tip, setTip] = useState(false)
  const inactive = creating || blocked
  return (
    <span className="relative shrink-0" onMouseEnter={() => setTip(true)} onMouseLeave={() => setTip(false)}>
      <Button variant="outline" size="sm" aria-disabled={inactive || undefined} aria-describedby={blocked ? "coordinator-new-tip" : undefined}
        aria-label="Nouvelle conversation" onFocus={() => setTip(true)} onBlur={() => setTip(false)}
        onKeyDown={(e) => { if (e.key === "Escape") setTip(false) }}
        onClick={(e) => { if (inactive) { e.preventDefault(); setTip(true); return } onStart() }}
        className="gap-1.5 aria-disabled:cursor-not-allowed aria-disabled:opacity-50 pointer-coarse:min-h-11">
        {creating ? <Spinner /> : <PlusIcon aria-hidden />}<span className="@max-lg:sr-only">{creating ? "Création…" : "Nouvelle conversation"}</span>
      </Button>
      {blocked && (
        <span id="coordinator-new-tip" role="tooltip" hidden={!tip}
          className="absolute top-full right-0 z-20 mt-1.5 w-60 rounded-md border bg-popover px-2.5 py-1.5 text-meta text-popover-foreground shadow-md">
          {NEW_BLOCKED}
        </span>
      )}
    </span>
  )
}

function LinkBadge({ status, onRetry, retryLabel }: { status: StreamStatus; onRetry: () => void; retryLabel: string }) {
  if (status === "live") return <Pill tone="ok" className="gap-1.5"><span aria-hidden className="size-1.5 rounded-full bg-ok" />En direct</Pill>
  if (status === "ended" || status === "error") return (
    <span className="flex items-center gap-1.5">
      <Pill tone={status === "error" ? "bad" : "muted"} icon={<WifiSlashIcon aria-hidden className="size-3.5" />}>{status === "error" ? "Flux refusé" : "Flux fermé"}</Pill>
      <Button variant="outline" size="sm" onClick={onRetry}><ArrowClockwiseIcon aria-hidden />{retryLabel}</Button>
    </span>
  )
  return <Pill tone={status === "reconnecting" ? "warn" : "muted"} icon={<Spinner className="size-3" />}>{status === "reconnecting" ? "Reconnexion…" : "Connexion…"}</Pill>
}

function EmptyState({ onPick }: { onPick: (t: string) => void }) {
  return (
    <div className="m-auto flex w-full max-w-2xl flex-col items-center gap-4 py-4 text-center @lg:gap-5 @lg:py-6">
      <span aria-hidden className="coord-emblem grid size-14 place-items-center rounded-2xl bg-nav/12 text-nav @max-lg:hidden"><SparkleIcon weight="fill" className="size-7" /></span>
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

function OwnerBubble({ text, pending, note }: { text: string; pending?: Outgoing["status"]; note?: string }) {
  return (
    <div className="coord-in flex max-w-[min(86%,48rem)] flex-col items-end gap-1 self-end">
      <span className="sr-only">Vous :</span>
      <div className={cn("rounded-2xl rounded-br-md bg-tint px-3.5 py-2.5 whitespace-pre-wrap [overflow-wrap:anywhere]", pending && "opacity-75")}>{text}</div>
      {pending === "sending" && <span className="text-meta text-muted-foreground">Envoi…</span>}
      {pending === "unknown" && (
        <p className="m-0 flex items-start gap-1.5 text-right text-meta text-warn [overflow-wrap:anywhere]"><QuestionIcon aria-hidden className="mt-0.5 size-3.5 shrink-0" /><span>Statut inconnu : ce message a pu être reçu ou non. {note} Il n’est pas renvoyé automatiquement ; il apparaîtra ici s’il est arrivé.</span></p>
      )}
    </div>
  )
}

function ItemView({ item, view, connection }: { item: Item; view: SessionView; connection: Connection }) {
  switch (item.kind) {
    case "captain": return <OwnerBubble text={item.text} />
    case "turn": return <TurnView turn={item} view={view} connection={connection} />
    case "permission": {
      const perm = view.permissions[item.requestId]
      return perm ? <PermissionCard perm={perm} connection={connection} /> : null
    }
    case "notice": return <p className={cn("m-0 self-center rounded-md bg-muted px-3 py-1.5 text-meta [overflow-wrap:anywhere]", item.tone === "error" ? "text-destructive" : "text-muted-foreground")}>{item.text}</p>
    // Other session lines (wake, beacon, subagent result, memory, goal) are shown as quiet notes, as text.
    case "wake": case "beacon": case "subagent-result":
      return <div className="self-center max-w-prose rounded-md border border-dashed px-3 py-2 text-meta text-muted-foreground"><Markdown text={item.text} className="coord-md" /></div>
    case "remembered": return <p className="m-0 self-center text-meta text-muted-foreground">Mémorisé : {item.title}</p>
    case "goal-note": return <p className="m-0 self-center text-meta text-muted-foreground">{item.text}</p>
  }
}

function TurnView({ turn, view, connection }: { turn: Turn; view: SessionView; connection: Connection }) {
  const live = turn.status === "running" || turn.status === "yielded"
  const lastText = turn.parts.length - 1 - [...turn.parts].reverse().findIndex((p) => p.type === "text")
  const hasOutput = turn.parts.length > 0
  return (
    <article aria-label="Réponse du coordinateur" className="coord-in grid grid-cols-[1.75rem_minmax(0,1fr)] gap-x-3">
      <span aria-hidden className="mt-0.5 grid size-7 place-items-center rounded-lg bg-nav/14 text-nav"><SparkleIcon weight="fill" className="size-4" /></span>
      <div className="flex min-w-0 flex-col gap-2.5">
        <span className="flex items-center gap-1.5 text-meta text-muted-foreground">
          <span className="font-medium text-foreground">Coordinateur</span>
          {turn.status === "running" && <span className="ml-1 inline-flex items-center gap-1"><span className="coord-pulse size-1.5 rounded-full bg-ok" aria-hidden />en cours</span>}
          {turn.status === "yielded" && <span className="ml-1">· attend votre réponse</span>}
        </span>
        {turn.parts.map((part, i) => {
          switch (part.type) {
            case "reasoning": {
              const t = turn.reasoning[part.stepId]
              return t ? <Reasoning key={`r${i}`} text={t} live={turn.status === "running"} /> : null
            }
            case "text": return <Markdown key={`t${i}`} text={part.text} className={cn("coord-md max-w-[90ch] leading-relaxed [overflow-wrap:anywhere]", turn.status === "running" && i === lastText && i === turn.parts.length - 1 && "coord-streaming")} />
            case "tools": return <ToolGroup key={`c${i}`} calls={part.calls.map((id) => view.tools[id]).filter((c): c is ToolCall => c !== undefined)} />
            case "permission": {
              const perm = view.permissions[part.requestId]
              return perm ? <PermissionCard key={`p${i}`} perm={perm} connection={connection} /> : null
            }
            case "question": return (
              <div key={`q${i}`} className="rounded-lg border bg-card px-3 py-2">
                <p className="m-0 text-meta font-medium text-muted-foreground">Question</p>
                <Markdown text={part.text} className="coord-md" />
                <p className="m-0 mt-1 text-meta text-muted-foreground">Répondez dans le champ ci-dessous.</p>
              </div>
            )
          }
        })}
        {live && !hasOutput && <p className="shimmer m-0">Réfléchit…</p>}
        {turn.status === "error" && (
          <p className="m-0 flex items-start gap-1.5 rounded-md bg-destructive/8 px-3 py-2 text-meta text-destructive [overflow-wrap:anywhere]">
            <WarningCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0" /><span>Tour en erreur : {turn.error || "le serveur n’a pas donné de raison."}</span>
          </p>
        )}
        {turn.status === "interrupted" && <p className="m-0 text-meta text-muted-foreground">Arrêté.</p>}
      </div>
    </article>
  )
}

function Reasoning({ text, live }: { text: string; live: boolean }) {
  return (
    <details className="more text-meta text-muted-foreground">
      <summary className="inline-flex min-h-7 items-center gap-1 rounded text-accent-text">{live ? "Réflexion en cours" : "Raisonnement"}</summary>
      <p className="m-0 mt-1 whitespace-pre-wrap border-l-2 border-border pl-3 [overflow-wrap:anywhere]">{text}</p>
    </details>
  )
}

const TOOL_STATE: Record<ToolCall["status"], { label: string; tone: "muted" | "ok" | "bad" | "warn" }> = {
  running: { label: "En cours", tone: "muted" }, ok: { label: "Terminé", tone: "ok" }, error: { label: "Échec", tone: "bad" },
  denied: { label: "Refusé", tone: "warn" }, interrupted: { label: "Interrompu", tone: "warn" },
}

/** The proposal cards a later proposal replaced (tool call ids), for the whole conversation shown. */
const ReplacedCtx = createContext<Set<string>>(new Set())

/** Every tool call of the conversation, in the order shown. */
function orderedCalls(view: SessionView): ToolCall[] {
  const out: ToolCall[] = []
  for (const item of view.items) if (item.kind === "turn") for (const part of item.parts) if (part.type === "tools") for (const id of part.calls) { const c = view.tools[id]; if (c) out.push(c) }
  return out
}

function ToolGroup({ calls }: { calls: ToolCall[] }) {
  const replaced = useContext(ReplacedCtx)
  return (
    <div className="flex flex-col gap-2">
      {calls.map((c) => {
        const proposal = proposalOf(c)
        return (
          <div key={c.id} className="flex flex-col gap-2">
            <ToolRow call={c} />
            {proposal && <ProposalCard p={proposal} replaced={replaced.has(c.id)} />}
          </div>
        )
      })}
    </div>
  )
}

/** A tool call, folded to one line: a French label and a summary from its arguments (withnav/toolLabel.ts); the raw name, arguments and output one click away. */
function ToolRow({ call }: { call: ToolCall }) {
  const { app } = useStore()
  const lookup: Lookup = {
    task: (id) => { const t = app?.tasks.find((x) => String(x.id) === id); return t ? String(t.title) : null },
    workflow: (id) => { const w = app?.workflows.find((x) => String(x.id) === id); return w ? String(w.name) : null },
  }
  const d = describeTool(call.name, call.args, lookup)
  const s = TOOL_STATE[call.status]
  const icon = call.status === "running" ? <Spinner className="size-4 text-muted-foreground" />
    : call.status === "ok" ? <CheckCircleIcon aria-hidden weight="fill" className="size-4 text-ok" />
      : call.status === "error" ? <WarningCircleIcon aria-hidden weight="fill" className="size-4 text-destructive" />
        : <QuestionIcon aria-hidden className="size-4 text-warn" />
  const failed = call.status === "error" && call.output
  return (
    <details className={cn("group rounded-lg border bg-card/70 text-meta", call.status === "error" && "border-destructive/40 bg-destructive/4")}>
      <summary className="flex min-h-10 cursor-pointer list-none items-center gap-2 rounded-lg px-3 py-1.5 hover:bg-muted/50 [&::-webkit-details-marker]:hidden">
        {icon}
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="flex min-w-0 flex-col gap-0.5 @lg:flex-row @lg:items-baseline @lg:gap-2">
            <span className="shrink-0 text-foreground">{d.label}</span>
            <span className="min-w-0 truncate text-muted-foreground" title={d.summary}>{d.summary}</span>
          </span>
          {failed && <span className="min-w-0 text-destructive [overflow-wrap:anywhere]">{call.output!.split("\n")[0].slice(0, 200)}</span>}
        </span>
        <Pill tone={s.tone}>{s.label}</Pill>
        <CaretDownIcon aria-hidden className="size-3.5 shrink-0 text-muted-foreground transition-transform group-open:rotate-180 motion-reduce:transition-none" />
      </summary>
      <div className="flex flex-col gap-2 border-t px-3 py-2.5">
        <p className="m-0 text-muted-foreground">Outil : <code className="font-mono text-foreground [overflow-wrap:anywhere]">{call.name}</code></p>
        {call.output ? (
          <figure className="m-0 flex flex-col gap-1">
            <figcaption className="text-muted-foreground">Sortie de l’outil</figcaption>
            <pre className="m-0 max-h-56 overflow-auto rounded-md bg-code p-2.5 font-mono whitespace-pre-wrap text-code-foreground [overflow-wrap:anywhere]">{call.output.length > 4000 ? `${call.output.slice(0, 4000)}\n…` : call.output}</pre>
          </figure>
        ) : <p className="m-0 text-muted-foreground">{call.status === "running" ? "En attente du résultat." : "Aucune sortie."}</p>}
        {call.args !== undefined && (
          <More label="Arguments envoyés à l’outil">
            <pre className="m-0 max-h-56 overflow-auto rounded-md bg-code p-2.5 font-mono whitespace-pre-wrap text-code-foreground [overflow-wrap:anywhere]">{(() => { const t = pretty(call.args); return t.length > 4000 ? `${t.slice(0, 4000)}\n…` : t })()}</pre>
          </More>
        )}
      </div>
    </details>
  )
}

/** What the held call would do, as webui's PermissionCard preview: the command, or the path and the lines it writes. */
function preview(perm: Permission): { title: string; path?: string; lines: { kind: "add" | "del" | "ctx"; text: string }[]; extra?: string; args: unknown; parsed: boolean } {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let args: any
  try { args = JSON.parse(perm.arguments) } catch {
    return { title: describeTool(perm.tool, undefined).label, lines: [], args: undefined, parsed: false, extra: "Arguments raccourcis par le serveur : l’appel complet n’est pas affiché ici (voir Détails techniques)." }
  }
  const s = (key: string) => (typeof args?.[key] === "string" ? (args[key] as string) : "")
  const cap = (text: string) => text.split("\n").slice(0, 40)
  // The command and the written lines are what the owner judges, so they show for WithNav's shell and file tools only.
  switch (isFileTool(perm.tool) ? perm.tool : "") {
    case "bash": return { title: "Exécuter une commande", lines: [{ kind: "ctx", text: `$ ${s("command")}` }], args, parsed: true }
    case "write": return { title: "Écrire un fichier", path: s("path"), lines: cap(s("content")).map((text) => ({ kind: "add", text: `+ ${text}` })), args, parsed: true }
    case "edit": return {
      title: "Modifier un fichier", path: s("path"), args, parsed: true,
      lines: [...cap(s("old_string")).map((text) => ({ kind: "del" as const, text: `- ${text}` })), ...cap(s("new_string")).map((text) => ({ kind: "add" as const, text: `+ ${text}` }))],
    }
    default: return { title: describeTool(perm.tool, args).label, lines: [], args, parsed: true }
  }
}
const PERM_ICON = { write: FilePlusIcon, edit: PencilSimpleIcon, bash: TerminalIcon } as const
const REJECT_MAX = 2048

/**
 * A permission the session waits on. Only an explicit click answers it, once, bound to its call and turn. The server's
 * accept is not the decision: the card says decided when permission.resolved arrives. A lost answer is never resent on
 * its own; "Renvoyer" is the owner's own click (the server refuses a second answer as stale).
 */
function PermissionCard({ perm, connection }: { perm: Permission; connection: Connection }) {
  const [sending, setSending] = useState<PermissionDecision | null>(null)
  const [sent, setSent] = useState<PermissionDecision | null>(null)
  const [unknown, setUnknown] = useState<PermissionDecision | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [closed, setClosed] = useState(false)
  const [message, setMessage] = useState("")
  const summary = useRef<HTMLElement>(null)
  const { app } = useStore()
  const lookup: Lookup = {
    task: (id) => { const t = app?.tasks.find((x) => String(x.id) === id); return t ? String(t.title) : null },
    workflow: (id) => { const w = app?.workflows.find((x) => String(x.id) === id); return w ? String(w.name) : null },
  }
  const view = preview(perm)
  const Icon = PERM_ICON[perm.tool as keyof typeof PERM_ICON] ?? ShieldWarningIcon
  const waiting = !perm.resolution
  const live = waiting && !sent && !closed
  const bytes = new TextEncoder().encode(message).length
  // Focus follows the card only when it resolves while shown (its buttons vanish); a card replayed already resolved from
  // history takes no focus.
  const wasWaiting = useRef(waiting)
  useEffect(() => {
    if (wasWaiting.current && !waiting) summary.current?.focus({ preventScroll: true })
    wasWaiting.current = waiting
  }, [waiting])
  const answer = async (decision: PermissionDecision) => {
    if (sending) return
    setSending(decision)
    setError(null)
    setUnknown(null)
    try {
      const r = await withnav.answerPermission(connection, perm.requestId, decision, { callDigest: perm.callDigest, turnId: perm.turnId }, decision === "reject" ? message.trim() || undefined : undefined)
      if (r && r.accepted === false) setError("Le serveur n’a pas accepté ce choix : rien n’a été autorisé par ce clic.")
      else setSent(decision)
    } catch (e) {
      if (e instanceof HttpError && e.status === 0) setUnknown(decision)
      else if (e instanceof HttpError && e.status === 409) setClosed(true)
      setError(permissionAnswerError(e))
    } finally { setSending(null) }
  }
  const LABEL: Record<PermissionDecision, string> = { allow_once: "Autoriser une fois", allow_always: "Toujours autoriser", reject: "Refuser" }
  const title = view.title
  const sentence = permissionSentence(perm.tool, view.args, lookup)
  const reason = perm.reason ? reasonFr(perm.reason) ?? perm.reason : ""
  // A known tool says what it does in its sentence; an unknown one lists its arguments briefly, never as raw JSON.
  const list = isKnownTool(perm.tool) ? [] : argList(view.args)
  // The folder (or a site) is where WithNav's own file, shell and web tools act; an MCP call's scope is not its own.
  const local = parseToolName(perm.tool).server === null
  const showScope = !!perm.scope.value && local && (perm.scope.kind === "origin" ? perm.tool === "fetch" : isFileTool(perm.tool))
  const body = (
    <>
      {reason && <p className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">{reason}</p>}
      {view.lines.length > 0 && (
        <div className="max-h-56 overflow-auto rounded-md border bg-background/80 px-3 py-2 font-mono text-meta">
          {view.lines.map((l, i) => <div key={i} className={cn("whitespace-pre-wrap [overflow-wrap:anywhere]", l.kind === "add" && "text-ok", l.kind === "del" && "text-destructive")}>{l.text || " "}</div>)}
        </div>
      )}
      {list.length > 0 && (
        <dl className="m-0 grid grid-cols-[minmax(5rem,auto)_minmax(0,1fr)] gap-x-3 gap-y-0.5 rounded-md border bg-background/80 px-3 py-2 text-meta">
          {list.map((x, i) => <div key={i} className="contents"><dt className="text-muted-foreground [overflow-wrap:anywhere]">{x.key}</dt><dd className="m-0 [overflow-wrap:anywhere]">{x.value}</dd></div>)}
        </dl>
      )}
      {view.extra && <p className="m-0 text-meta text-muted-foreground">{view.extra}</p>}
      {showScope && <p className="m-0 text-meta text-muted-foreground"><span>{perm.scope.kind === "origin" ? "Site" : "Dossier"} : </span><code className="font-mono [overflow-wrap:anywhere]">{perm.scope.value}</code></p>}
      <More label="Détails techniques">
        <p>Outil : <code className="font-mono [overflow-wrap:anywhere]">{perm.tool}</code></p>
        {perm.arguments && perm.arguments.trim() !== "{}" && (
          <div><p>Arguments transmis :</p><pre className="m-0 max-h-56 overflow-auto rounded-md bg-code p-2.5 font-mono whitespace-pre-wrap text-code-foreground [overflow-wrap:anywhere]">{view.parsed ? pretty(view.args) : perm.arguments.slice(0, 4000)}</pre></div>
        )}
        {perm.reason && reason !== perm.reason && <p>Raison donnée par le serveur : <span className="[overflow-wrap:anywhere]">{perm.reason}</span></p>}
        {perm.alwaysLabel !== undefined && <p>Règle « toujours » proposée : <code className="font-mono [overflow-wrap:anywhere]">{perm.alwaysLabel}</code></p>}
      </More>
    </>
  )
  if (!waiting) {
    // Resolved: one line (what was decided, for which action), the details one click away. No action is offered.
    const d = decisionOf(perm)
    return (
      <details className="group rounded-lg border bg-card/70 text-meta" aria-label={`Autorisation : ${d.text} · ${title}`}>
        <summary ref={summary} className="flex min-h-10 cursor-pointer list-none items-center gap-2 rounded-lg px-3 py-1.5 hover:bg-muted/50 [&::-webkit-details-marker]:hidden pointer-coarse:min-h-11">
          {d.tone === "ok" ? <CheckCircleIcon aria-hidden weight="fill" className="size-4 shrink-0 text-ok" />
            : d.tone === "no" ? <XCircleIcon aria-hidden weight="fill" className="size-4 shrink-0 text-destructive" />
              : <ShieldWarningIcon aria-hidden className="size-4 shrink-0 text-muted-foreground" />}
          <span className="min-w-0 flex-1 truncate"><span className="font-medium text-foreground">{d.text}</span><span className="text-muted-foreground"> · {title}</span></span>
          <CaretDownIcon aria-hidden className="size-3.5 shrink-0 text-muted-foreground transition-transform group-open:rotate-180 motion-reduce:transition-none" />
        </summary>
        <div className="flex flex-col gap-2.5 border-t px-3 py-2.5">
          {view.path && <p className="m-0 font-mono text-muted-foreground [overflow-wrap:anywhere]">{view.path}</p>}
          {body}
          <div role="status" className="rounded-md bg-muted/60 px-3 py-2 [overflow-wrap:anywhere]"><Outcome perm={perm} /></div>
        </div>
      </details>
    )
  }
  return (
    <article aria-label={`Autorisation : ${view.title}`} className={cn("flex flex-col gap-3 rounded-xl border p-4", waiting ? "border-warn/55 bg-warn/6 shadow-xs" : "bg-card")}>
      <div className="flex flex-wrap items-center gap-2">
        <Icon aria-hidden className={cn("size-5", waiting ? "text-warn" : "text-muted-foreground")} />
        <Pill tone={waiting ? "warn" : "muted"}>{waiting ? "Autorisation demandée" : "Autorisation"}</Pill>
      </div>
      <h3 className="m-0 text-lead font-semibold leading-snug [overflow-wrap:anywhere]">{sentence}</h3>
      {body}
      {waiting && perm.review && <ReviewLine review={perm.review} />}
      {live ? (
        <>
          <div className="grid grid-cols-1 gap-2 @md:flex @md:flex-wrap">
            <Button disabled={!!sending} onClick={() => void answer("allow_once")} aria-label={`Autoriser une fois : ${title}`} className="min-h-10 pointer-coarse:min-h-11">{sending === "allow_once" && <Spinner />}Autoriser une fois</Button>
            {perm.alwaysLabel !== undefined && <Button variant="outline" disabled={!!sending} onClick={() => void answer("allow_always")} aria-label={`Toujours autoriser : ${title}`} className="min-h-10 pointer-coarse:min-h-11">{sending === "allow_always" && <Spinner />}Toujours autoriser</Button>}
            <Button variant="destructive" disabled={!!sending || bytes > REJECT_MAX} onClick={() => void answer("reject")} aria-label={`Refuser : ${title}`} className="min-h-10 pointer-coarse:min-h-11">{sending === "reject" && <Spinner />}Refuser</Button>
          </div>
          {perm.alwaysLabel !== undefined && <p className="m-0 text-meta text-muted-foreground"><strong className="font-medium text-foreground">Toujours</strong> : {alwaysFr(perm.alwaysLabel)}.</p>}
          <label className="flex flex-col gap-1 text-meta text-muted-foreground">
            <span>Message avec le refus (facultatif)</span>
            <input value={message} disabled={!!sending} onChange={(e) => setMessage(e.target.value)} aria-invalid={bytes > REJECT_MAX || undefined}
              className="min-h-9 rounded-md border bg-background px-2.5 text-body text-foreground outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/30" />
            {bytes > REJECT_MAX && <span className="text-destructive">Le message de refus doit faire au plus 2048 octets (UTF-8).</span>}
          </label>
          {unknown && (
            <div role="alert" className="flex flex-col items-start gap-2 rounded-md bg-warn/10 px-3 py-2 text-meta text-warn">
              <span>Choix « {LABEL[unknown]} » : résultat inconnu. {error} Il n’est pas renvoyé automatiquement ; la carte se mettra à jour si le serveur l’a reçu.</span>
              <Button variant="outline" size="sm" onClick={() => void answer(unknown)} disabled={!!sending}>Renvoyer « {LABEL[unknown]} »</Button>
            </div>
          )}
          {error && !unknown && <p role="alert" className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">{error}</p>}
        </>
      ) : (
        <div role="status" className="rounded-md bg-muted/60 px-3 py-2 text-meta [overflow-wrap:anywhere]">
          {closed ? <span>{error}</span> : <span className="flex items-start gap-1.5"><Spinner className="mt-0.5 size-3.5 shrink-0" />Choix envoyé : « {LABEL[sent!]} ». En attente de la confirmation du serveur.</span>}
        </div>
      )}
    </article>
  )
}

function ReviewLine({ review }: { review: NonNullable<Permission["review"]> }) {
  const text = review.state === "reviewing" ? "La métacognition examine la demande…" : review.state === "wait" ? "La métacognition vous laisse décider." : review.state === "held" ? "Gardée pour vous : l’examen s’est arrêté." : review.state === "unavailable" ? "Pas d’examen automatique : à vous de décider." : ""
  if (!text) return null
  return <p className="m-0 text-meta text-muted-foreground">{text}{review.conclusion ? ` ${review.conclusion}` : ""}</p>
}

/**
 * The resolved card's one line: what was decided, in a few words. An answer this page doesn't know is not dressed up as
 * an allow or a refusal: it reads "Terminée", and the full outcome below gives the server's word.
 */
function decisionOf(perm: Permission): { text: string; tone: "ok" | "no" | "neutral" } {
  if (perm.approvedBy === "metacognition" && perm.resolution?.startsWith("allow")) return { text: "Autorisé une fois par la métacognition", tone: "ok" }
  switch (perm.resolution) {
    case "allow_once": return { text: "Autorisé une fois", tone: "ok" }
    case "allow_folder": return { text: `Autorisé pour ce ${perm.scope.kind === "origin" ? "site" : "dossier"}`, tone: "ok" }
    case "allow_always": return perm.alwaysSaved === false ? { text: "Exécuté une fois, règle non enregistrée", tone: "no" } : { text: "Toujours autorisé", tone: "ok" }
    case "allow_skill_machine": return { text: "Autorisé sur cette machine", tone: "ok" }
    case "allow_config_session": return { text: "Autorisé pour cette session", tone: "ok" }
    case "reject": case "deny": return { text: "Refusé", tone: "no" }
    case "cancelled": return { text: "Annulée, rien d’autorisé", tone: "neutral" }
    case "expired": return { text: "Expirée, rien d’autorisé", tone: "neutral" }
    default: return { text: "Terminée", tone: "neutral" }
  }
}

/** How the request ended, in the words of webui's Outcome. */
function Outcome({ perm }: { perm: Permission }) {
  const ok = (t: string) => <span className="flex items-start gap-1.5 font-medium"><CheckCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-ok" />{t}</span>
  const no = (t: string) => <span className="flex items-start gap-1.5 font-medium"><XCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-destructive" />{t}</span>
  if (perm.approvedBy === "metacognition" && perm.resolution?.startsWith("allow")) return ok("Autorisé une fois par la métacognition.")
  switch (perm.resolution) {
    case "allow_once": return ok("Autorisé une fois.")
    case "allow_folder": return ok(`Autorisé pour ce ${perm.scope.kind === "origin" ? "site" : "dossier"}.`)
    case "allow_always": return perm.alwaysSaved === false ? no(`Règle « toujours » non enregistrée : ${perm.message ?? "erreur inconnue"} ; exécuté une fois.`) : ok("Toujours autorisé.")
    case "allow_skill_machine": return ok("Script de ce skill autorisé sur cette machine.")
    case "allow_config_session": return ok("Configuration WithNav autorisée pour cette session.")
    case "reject": case "deny": return no(`Refusé.${perm.message && perm.message !== "the user denied this tool call" ? ` ${perm.message}` : " Le coordinateur cherche une autre voie."}`)
    case "cancelled": return <span>Annulée : le tour s’est arrêté avant une réponse. Rien n’a été autorisé.</span>
    case "expired": return <span>Expirée : la session a redémarré. Rien n’a été autorisé.</span>
    default: return <span>Fin : « {perm.resolution} ».</span>
  }
}

const STATUS_LABEL: Record<ProposalStatus, { label: string; tone: "accent" | "ok" | "muted" | "warn" | "bad" }> = {
  pending: { label: "Changement à approuver", tone: "accent" }, approved: { label: "Approuvée", tone: "ok" },
  refused: { label: "Refusée", tone: "muted" }, superseded: { label: "Remplacée", tone: "muted" }, invalid: { label: "Invalide", tone: "bad" },
  unknown: { label: "Statut inconnu", tone: "warn" },
}
const sameWorkflow = (a: Workflow, b: Workflow) => JSON.stringify(a) === JSON.stringify(b)

/**
 * The card for one workflow_propose result. Approve shows on a pending proposal with a readable workflow and no
 * error, refuse on any pending one; each is sent once, on the owner's click, to the prototype's /api/approve or
 * /api/refuse. The status shown is the tool's, from when it answered: a reopened conversation can't know a later
 * decision, so the server is the judge when acting (a 409 says it no longer holds the proposal). A lost answer is never
 * resent; the state is read again to say what is now active.
 */
function ProposalCard({ p, replaced }: { p: ToolProposal; replaced: boolean }) {
  const { refresh } = useStore()
  const [local, setLocal] = useState<{ state: "sending" | "approved" | "refused" | "gone" | "unknown" | "failed"; approve: boolean; note: string } | null>(null)
  const busy = useRef(false)
  const status = useRef<HTMLParagraphElement>(null)
  const title = p.workflow?.name ? String(p.workflow.name) : "Proposition sans workflow lisible"
  const decided = local && local.state !== "sending" && local.state !== "failed"
  const live = p.status === "pending" && !decided
  const canApprove = approvable(p)
  const sendingNow = local?.state === "sending"
  useEffect(() => { if (decided) status.current?.focus({ preventScroll: true }) }, [decided])
  const decide = async (approve: boolean) => {
    if (busy.current || !live || (approve && !canApprove)) return
    busy.current = true
    setLocal({ state: "sending", approve, note: "" })
    const r = await decideProposal(p, approve)
    busy.current = false
    const verb = approve ? "L’approbation" : "Le refus"
    if (r.ok) {
      setLocal({ state: approve ? "approved" : "refused", approve, note: "" })
      void refresh()
    } else if (r.uncertain) {
      setLocal({ state: "unknown", approve, note: `${verb} a pu être enregistré ou non : ${r.error} Il n’est pas renvoyé, pour ne pas agir deux fois. Lecture de l’état…` })
      const fresh = await refresh()
      const active = fresh && p.workflow ? fresh.workflows.some((w) => sameWorkflow(w, p.workflow!)) : false
      setLocal({ state: "unknown", approve, note: `${verb} a pu être enregistré ou non : ${r.error} Il n’est pas renvoyé, pour ne pas agir deux fois. ${!fresh ? "L’état n’a pas pu être relu ; réessayez « Actualiser »." : active ? "État relu : un workflow actif est identique à cette proposition." : "État relu : aucun workflow actif n’est identique à cette proposition."}` })
    } else if (r.status === 409) {
      setLocal({ state: "gone", approve, note: `Le serveur ne garde plus cette proposition : ${r.error} Elle a pu être remplacée par une plus récente, ou déjà décidée.` })
    } else {
      setLocal({ state: "failed", approve, note: `${verb} n’a pas été enregistré : ${r.error}` })
    }
  }
  const s = STATUS_LABEL[local?.state === "approved" ? "approved" : local?.state === "refused" ? "refused" : local?.state === "gone" || local?.state === "unknown" ? "unknown" : p.status]
  // Replaced, by its own status or by a later proposal naming it: one line, no action. A decision this tab recorded or
  // whose outcome is unknown keeps its full card, since it says something the replacement does not.
  const keepsLocal = local?.state === "approved" || local?.state === "refused" || local?.state === "unknown" || local?.state === "sending"
  if ((p.status === "superseded" || replaced) && !keepsLocal) return (
    <details className="group rounded-lg border bg-card/70 text-meta" aria-label={`Proposition remplacée : ${title}`}>
      <summary className="flex min-h-10 cursor-pointer list-none items-center gap-2 rounded-lg px-3 py-1.5 hover:bg-muted/50 [&::-webkit-details-marker]:hidden pointer-coarse:min-h-11">
        <FlowArrowIcon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
        <span className="min-w-0 flex-1 truncate"><span className="font-medium text-foreground">Proposition remplacée</span><span className="text-muted-foreground"> · {title}</span></span>
        <CaretDownIcon aria-hidden className="size-3.5 shrink-0 text-muted-foreground transition-transform group-open:rotate-180 motion-reduce:transition-none" />
      </summary>
      <div className="flex flex-col gap-2 border-t px-3 py-2.5">
        <p className="m-0 text-muted-foreground">Une proposition plus récente l’a remplacée : celle-ci ne peut plus être approuvée.</p>
        {p.explanation && <p className="m-0 text-muted-foreground [overflow-wrap:anywhere]">{p.explanation}</p>}
        {p.workflow && <RuleSentence workflow={p.workflow} />}
      </div>
    </details>
  )
  return (
    <article aria-label={`Proposition de workflow : ${title}`} className={cn("flex flex-col gap-3 rounded-xl border bg-card p-4", live && "border-foreground/15 shadow-xs", live && !canApprove && "border-destructive/40")}>
      <div className="flex flex-wrap items-center gap-2">
        <FlowArrowIcon aria-hidden className="size-5 text-accent-text" />
        <Pill tone={s.tone}>{s.label}</Pill>
      </div>
      <h3 className="m-0 text-lead font-semibold leading-snug [overflow-wrap:anywhere]">{title}</h3>
      {p.explanation && <p className="m-0 text-muted-foreground [overflow-wrap:anywhere]">{p.explanation}</p>}
      {p.errors.length > 0 && (
        <div className="flex flex-col gap-1 rounded-md border border-destructive/50 bg-destructive/6 px-3 py-2">
          <p className="m-0 flex items-center gap-1.5 font-medium text-destructive"><WarningIcon aria-hidden className="size-4" />{plural(p.errors.length, "erreur")} : approbation impossible</p>
          <ul className="m-0 flex flex-col gap-0.5 pl-5 text-meta [overflow-wrap:anywhere]">{p.errors.map((e, i) => <li key={i}>{e}</li>)}</ul>
        </div>
      )}
      {p.workflow ? (
        <>
          <RuleSentence workflow={p.workflow} />
          <More label={`Détails : règle exacte · ${plural(Array.isArray(p.workflow.steps) ? p.workflow.steps.length : 0, "étape")}`}>
            <div className="rounded-lg border bg-background p-3 text-body text-foreground">
              <WorkflowSteps workflow={p.workflow} />
              <p className="mt-2 text-meta text-muted-foreground">Proposition n° <span className="font-mono">{p.proposalId}</span> pour le serveur.</p>
            </div>
          </More>
        </>
      ) : <p className="m-0 text-muted-foreground">Le résultat ne contient pas de workflow lisible : cette proposition ne peut pas être approuvée.</p>}
      {live ? (
        <>
          <div className="grid grid-cols-1 gap-2 @md:flex @md:flex-wrap">
            <Button onClick={() => void decide(true)} disabled={!canApprove || sendingNow} aria-label={`Approuver : ${title}`} className="min-h-10 pointer-coarse:min-h-11">
              {sendingNow && local.approve ? <Spinner /> : <CheckCircleIcon aria-hidden />}{sendingNow && local.approve ? "Envoi…" : "Approuver"}
            </Button>
            <Button variant="outline" onClick={() => void decide(false)} disabled={sendingNow} aria-label={`Refuser : ${title}`} className="min-h-10 pointer-coarse:min-h-11">
              {sendingNow && !local.approve ? <Spinner /> : <XCircleIcon aria-hidden />}{sendingNow && !local.approve ? "Envoi…" : "Refuser"}
            </Button>
          </div>
          {local?.state === "failed" && <p role="alert" className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">{local.note}</p>}
          <p className="m-0 text-meta text-muted-foreground">{canApprove ? "Approuver active cette règle et l’enregistre, à la place de celle du même type. Ses outils sont simulés : rien n’est envoyé ni payé. Statut au moment de la proposition : si le serveur ne la garde plus, il le dira." : "Seul le refus est possible : la proposition n’est pas complète ou contient des erreurs."}</p>
        </>
      ) : (
        <p ref={status} tabIndex={-1} role="status" className="m-0 flex items-start gap-1.5 rounded-md bg-muted/60 px-3 py-2 text-meta outline-none focus-visible:ring-2 focus-visible:ring-ring [overflow-wrap:anywhere]">
          {local?.state === "unknown" ? <><QuestionIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-warn" /><span>{local.note}</span></>
            : local?.state === "gone" ? <span>{local.note}</span>
              : local?.state === "approved" || p.status === "approved" ? <><CheckCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-ok" /><span>Approuvée : la règle est active. Voir les <a className="text-accent-text underline underline-offset-4" href="#workflows">workflows</a>.</span></>
                : local?.state === "refused" || p.status === "refused" ? <><XCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-muted-foreground" /><span>Refusée : rien n’a changé dans les règles actives.</span></>
                  : p.status === "invalid" ? <><WarningIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-destructive" /><span>Proposition invalide : elle ne peut pas être approuvée. Décrivez la correction dans un nouveau message.</span></>
                    : <span>Statut « inconnu » pour cette page : aucune action possible d’ici.</span>}
        </p>
      )}
    </article>
  )
}
