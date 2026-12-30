import { useCallback, useEffect, useRef, useState } from "react"
import { ArrowRightIcon, CheckIcon } from "@phosphor-icons/react"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { typo } from "../display/values"
import { Markdown } from "../lib/markdown"
import type { AcpDeclared } from "./admin/acp-api"
import { AgentForm, LIMITS, REASONS } from "./admin/acp-form"
import { EngineError, answerProposal, getProposal, MAYBE_DONE, probe, reasonOf, type NewScheduledTask, type ProposalView } from "./api"
import { McpConnect, type McpPicked } from "./mcp-connect"
import { ScheduledTaskForm, refreshScheduledTasks } from "./scheduled-tasks"
import { usePersonaIds } from "./persona-names"
import { acceptedDefinition, ProposedDefinition, type Outcome } from "./proposed-definition"
import { ProposedApp } from "../apps/proposed"
import { refreshApps } from "../apps/client"

/** Tells an open Personas editor that a persona's file changed, so it reads it again unless the owner has a draft. */
export const DEFINITION_SAVED = "bosco:definition-saved"
/** Sent once a proposal was answered, so the page reads its waiting list again. */
export const PROPOSAL_ANSWERED = "bosco:proposal-answered"

const SETTLED_FR = {
  accepted: "Acceptée.",
  refused: "Écartée : rien n’a été écrit.",
  replaced: "Remplacée par une proposition plus récente.",
  withdrawn: "Retirée.",
}

/**
 * One proposal as Bosco has it now, to accept, correct or refuse: under the call that prepared it and in Aujourd'hui.
 * `away`: shown outside its conversation, which it then links. `pending`: changes each time the page reads the
 * engine; an open proposal is then read again, as its try may have run or it may be answered or blocked elsewhere.
 */
export function Proposal({ id, away = false, pending, onAnswered }: { id: string; away?: boolean; pending?: string; onAnswered?: (outcome: Outcome) => void }) {
  const [view, setView] = useState<ProposalView | null>(null)
  const [unread, setUnread] = useState<string | null>(null)
  const [notice, setNotice] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [correcting, setCorrecting] = useState(false)
  // What the owner chose of an MCP server, which only a try of it gives.
  const [picked, setPicked] = useState<McpPicked | null>(null)
  // What accepting a version just did: when it will run, which the settled proposal no longer says.
  const [done, setDone] = useState<string | null>(null)
  const settled = useRef(false)
  const read = useCallback(async () => {
    try {
      const next = await getProposal(id)
      setView(next)
      settled.current = !!next && next.state !== "open"
      setUnread(next ? null : "Bosco n’a plus cette proposition.")
    } catch (e) {
      setUnread(`Proposition illisible (${reasonOf(e)}) : son état n’est pas connu.`)
    }
  }, [id])
  useEffect(() => { if (!settled.current) void read() }, [read, pending])
  if (!view) return <p role="status" className="m-0 text-meta text-muted-foreground">{unread ?? "Lecture de la proposition…"}</p>
  const answer = async (choice: string, edited?: unknown) => {
    setBusy(true)
    setNotice(null)
    try {
      await answerProposal(view.id, view.shown, choice, edited)
      if (choice !== "refuse" && view.kind === "persona") window.dispatchEvent(new CustomEvent(DEFINITION_SAVED, { detail: view.target }))
      if (view.kind === "scheduled_task") void refreshScheduledTasks()
      if (view.kind === "app") void refreshApps()
      // The session names the owner's zone, which every time on the page is said in.
      if (view.target === "timezone") void probe()
      const activated = choice !== "refuse" && view.definition ? acceptedDefinition(view.definition) : null
      setDone(activated?.text ?? null)
      const page = choice !== "refuse" && !view.app?.removal ? view.app?.id : undefined
      onAnswered?.(activated ?? { text: `${view.summary} : ${choice === "refuse" ? "écartée" : "acceptée"}.`, bad: false, page })
    } catch (e) {
      const why = e instanceof EngineError ? e : null
      setNotice(why?.code === "proposal_changed" ? "Elle a changé depuis son affichage : la voici telle qu’elle est."
        : why?.fields[0]?.message ? `Refusé : ${REASONS[why.fields[0].message] ?? why.fields[0].message}` : why?.unknown ? `${MAYBE_DONE} Voici son état.` : `Réponse non confirmée (${reasonOf(e)}) : voici son état.`)
    }
    // What happened is what Bosco says.
    await read()
    window.dispatchEvent(new Event(PROPOSAL_ANSWERED))
    setBusy(false)
  }
  return (
    <article aria-label={view.summary} data-proposal={view.id} className="flex min-w-0 flex-col gap-3 rounded-xl border bg-card p-4 text-card-foreground">
      <div className="flex flex-wrap items-center gap-2">
        <Badge variant="outline">Proposition</Badge>
        <span className="font-semibold [overflow-wrap:anywhere]">{typo(view.summary)}</span>
      </div>
      {view.definition && view.state === "open" && (
        <ProposedDefinition offered={{ id: view.id, change: view.definition }} busy={busy} blocked={!!view.blocked} answer={(choice) => void answer(choice)} />
      )}
      {view.app && view.state === "open" && <ProposedApp app={view.app} />}
      <dl aria-label="Ce qui est proposé" className="m-0 grid grid-cols-[minmax(7rem,auto)_minmax(0,1fr)] gap-x-3 gap-y-1.5">
        {view.lines.map((l) => <div key={l.label} className="contents"><dt className="text-muted-foreground">{typo(l.label)}</dt><dd className="m-0 whitespace-pre-wrap [overflow-wrap:anywhere]">{l.value}</dd></div>)}
      </dl>
      {view.text && (
        <details open={view.state === "open"}>
          <summary className="cursor-pointer font-medium">{view.text.title}</summary>
          <Markdown text={view.text.markdown} className="mt-2 rounded-md bg-muted/50 p-2.5 text-meta [&_p]:my-1 [&_ul]:list-disc [&_ul]:pl-5" />
        </details>
      )}
      {view.kind === "outside_agent" && <p className="m-0 text-meta text-warn">{typo(LIMITS)}</p>}
      {view.warnings.map((w) => <p key={w} className="m-0 text-meta text-warn">{typo(w)}</p>)}
      {view.blocked && <p role="alert" className="m-0 text-meta text-warn">Ne peut plus être acceptée : {typo(view.blocked)}</p>}
      {notice && <p role="status" className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">{typo(notice)}</p>}
      {unread && <p role="status" className="m-0 text-meta text-destructive">{unread}</p>}
      {view.state !== "open" ? <p role="status" className="m-0 text-muted-foreground">{done ?? SETTLED_FR[view.state]}</p> : !view.definition && (
        <>
          <p className="m-0 text-meta text-muted-foreground">Rien n’est enregistré tant que vous n’avez pas accepté ; un message dans la conversation ne vaut pas accord.</p>
          {view.kind === "mcp_server" && <McpConnect view={view} reread={read} pick={setPicked} />}
          {correcting && <Correction view={view} answer={(edited) => answer(view.choices[0].id, edited)} />}
          <div className="flex flex-wrap gap-2">
            {!correcting && view.choices.map((c, i) => <Button key={c.id} variant={i === 0 ? "default" : "outline"} data-action={`proposal-${c.id}`} disabled={busy || !!view.blocked || (view.kind === "mcp_server" && !picked)} onClick={() => void answer(c.id, picked ?? undefined)}>{i === 0 && <CheckIcon aria-hidden />}{c.label}</Button>)}
            {!!view.edit && view.kind !== "mcp_server" && <Button variant="outline" data-action="proposal-correct" aria-expanded={correcting} disabled={busy} onClick={() => setCorrecting(!correcting)}>{correcting ? "Ne pas corriger" : "Corriger"}</Button>}
            <Button variant="outline" data-action="proposal-refuse" disabled={busy} onClick={() => void answer("refuse")}>Écarter</Button>
          </div>
        </>
      )}
      <div className="flex flex-wrap gap-x-3 gap-y-1 text-meta">
        {view.state === "accepted" && view.link && <ProposalLink href={view.link}>Ouvrir</ProposalLink>}
        {away && view.persona && view.conversation && <ProposalLink href={`#conversation/${encodeURIComponent(view.persona)}/${encodeURIComponent(view.conversation)}`}>Sa conversation</ProposalLink>}
      </div>
    </article>
  )
}

/** What its kind lets the owner correct, sent back with his acceptance. */
function Correction({ view, answer }: { view: ProposalView; answer: (edited: unknown) => Promise<void> }) {
  const personas = usePersonaIds()
  return (
    <div className="@container -mx-4 min-w-0">
      {view.kind === "outside_agent" ? (
        <div className="px-4">
          <AgentForm initial={view.edit as AcpDeclared} label={view.summary} busy={false} onSave={(agent) => void answer(agent)} />
        </div>
      ) : <ScheduledTaskForm personas={personas} initial={view.edit as NewScheduledTask} submitLabel={view.choices[0].label} send={answer} />}
    </div>
  )
}

const ProposalLink = ({ href, children }: { href: string; children: string }) => (
  <a href={href} className="inline-flex items-center gap-1 text-info no-underline hover:underline">{children}<ArrowRightIcon aria-hidden className="size-3.5" /></a>
)
