import { useCallback, useEffect, useState } from "react"
import { ArrowRightIcon, CheckIcon } from "@phosphor-icons/react"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Markdown } from "../lib/markdown"
import { EngineError, answerProposal, getProposal, reasonOf, type ProposalView } from "./api"
import type { Outcome } from "./cards"

/** Tells an open Personas editor that a persona's file changed, so it reads it again unless the owner has a draft. */
export const DEFINITION_SAVED = "assistant:definition-saved"
/** Sent once a proposal was answered, so every place on the page that shows one reads it again. */
export const PROPOSAL_ANSWERED = "assistant:proposal-answered"

const SETTLED_FR = {
  accepted: "Acceptée.",
  refused: "Écartée : rien n’a été écrit.",
  replaced: "Remplacée par une proposition plus récente.",
}

/**
 * One proposal as Bosco has it now, to accept or refuse: under the call that prepared it and in Aujourd'hui.
 * `away`: shown outside its conversation, which it then links.
 */
export function Proposal({ id, away = false, onAnswered }: { id: string; away?: boolean; onAnswered?: (outcome: Outcome) => void }) {
  const [view, setView] = useState<ProposalView | null>(null)
  const [unread, setUnread] = useState<string | null>(null)
  const [notice, setNotice] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const read = useCallback(async () => {
    try {
      const next = await getProposal(id)
      setView(next)
      setUnread(next ? null : "Bosco n’a plus cette proposition.")
    } catch (e) {
      setUnread(`Proposition illisible (${reasonOf(e)}) : son état n’est pas connu.`)
    }
  }, [id])
  useEffect(() => {
    void read()
    const again = () => void read()
    window.addEventListener(PROPOSAL_ANSWERED, again)
    return () => window.removeEventListener(PROPOSAL_ANSWERED, again)
  }, [read])
  if (!view) return <p role="status" className="m-0 text-meta text-muted-foreground">{unread ?? "Lecture de la proposition…"}</p>
  const answer = async (accept: boolean) => {
    setBusy(true)
    setNotice(null)
    try {
      await answerProposal(view.id, view.shown, accept)
      if (accept && view.kind === "persona") window.dispatchEvent(new CustomEvent(DEFINITION_SAVED, { detail: view.target }))
      onAnswered?.({ text: `${view.summary} : ${accept ? "acceptée" : "écartée"}.`, bad: false })
    } catch (e) {
      const why = e instanceof EngineError ? e : null
      setNotice(why?.code === "proposal_changed" ? "Elle a changé depuis son affichage : la voici telle qu’elle est."
        : why?.told ? `Refusé : ${why.told}` : `Réponse non confirmée (${reasonOf(e)}) : voici son état.`)
    }
    // Every copy on the page reads again, this one included: what happened is what Bosco says.
    window.dispatchEvent(new Event(PROPOSAL_ANSWERED))
    setBusy(false)
  }
  return (
    <article aria-label={view.summary} data-proposal={view.id} className="flex min-w-0 flex-col gap-3 rounded-xl border bg-card p-4 text-card-foreground">
      <div className="flex flex-wrap items-center gap-2">
        <Badge variant="outline">Proposition</Badge>
        <span className="font-semibold [overflow-wrap:anywhere]">{view.summary}</span>
      </div>
      <dl aria-label="Ce qui est proposé" className="m-0 grid grid-cols-[minmax(7rem,auto)_minmax(0,1fr)] gap-x-3 gap-y-1.5">
        {view.lines.map((l) => <div key={l.label} className="contents"><dt className="text-muted-foreground">{l.label}</dt><dd className="m-0 [overflow-wrap:anywhere]">{l.value}</dd></div>)}
      </dl>
      {view.text && (
        <details open={view.state === "open"}>
          <summary className="cursor-pointer font-medium">{view.text.title}</summary>
          <Markdown text={view.text.markdown} className="mt-2 rounded-md bg-muted/50 p-2.5 text-meta [&_p]:my-1 [&_ul]:list-disc [&_ul]:pl-5" />
        </details>
      )}
      {view.blocked && <p role="alert" className="m-0 text-meta text-warn">{view.blocked}</p>}
      {notice && <p role="status" className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">{notice}</p>}
      {unread && <p role="status" className="m-0 text-meta text-destructive">{unread}</p>}
      {view.state === "open" ? (
        <>
          <p className="m-0 text-meta text-muted-foreground">Rien n’est enregistré tant que vous n’avez pas accepté ; un message dans la conversation ne vaut pas accord.</p>
          <div className="flex flex-wrap gap-2">
            <Button data-action="proposal-accept" disabled={busy || !!view.blocked} onClick={() => void answer(true)}><CheckIcon aria-hidden />{view.accept}</Button>
            <Button variant="outline" data-action="proposal-refuse" disabled={busy} onClick={() => void answer(false)}>Écarter</Button>
          </div>
        </>
      ) : <p role="status" className="m-0 text-muted-foreground">{SETTLED_FR[view.state]}</p>}
      <div className="flex flex-wrap gap-x-3 gap-y-1 text-meta">
        {view.state === "accepted" && <ProposalLink href={view.link}>Ouvrir</ProposalLink>}
        {away && view.persona && view.conversation && <ProposalLink href={`#conversation/${encodeURIComponent(view.persona)}/${encodeURIComponent(view.conversation)}`}>Sa conversation</ProposalLink>}
      </div>
    </article>
  )
}

const ProposalLink = ({ href, children }: { href: string; children: string }) => (
  <a href={href} className="inline-flex items-center gap-1 text-info no-underline hover:underline">{children}<ArrowRightIcon aria-hidden className="size-3.5" /></a>
)
