import { useCallback, useEffect, useState } from "react"
import { RobotIcon, XIcon } from "@phosphor-icons/react"
import type { SessionView } from "@withnav/chat"
import { Button } from "@/components/ui/button"
import { Sheet, SheetClose, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet"
import { typo } from "../display/values"
import { acpRequest, AcpError, type AcpDeclared } from "./admin/acp-api"
import { acpRefusal, AgentForm, LIMITS } from "./admin/acp-form"
import { outcomeOf, record, useDraftOutcomes, type DraftOutcome } from "./persona-drafts"

/**
 * The agent the Coordinator prepared in a conversation with its `acp_agent_draft` tool
 * (crates/assistant/src/acp_agents.rs): only a successful call's result is read. A draft writes and starts nothing.
 */
export type AcpDraft = AcpDeclared & { call: string; baseRevision: string }

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)

/** The drafts of a conversation's successful `acp_agent_draft` calls, oldest first. */
export function acpDraftsIn(view: SessionView): AcpDraft[] {
  const out: AcpDraft[] = []
  for (const call of Object.values(view.tools)) {
    if (call.name !== "acp_agent_draft" || call.status !== "ok" || !call.output) continue
    let parsed: unknown
    try { parsed = JSON.parse(call.output) } catch { continue }
    if (!isObject(parsed) || parsed.saved !== false || !isObject(parsed.draft)) continue
    const d = parsed.draft
    if (typeof d.id !== "string" || typeof d.name !== "string" || typeof d.folder !== "string" || typeof d.mode !== "string" || typeof d.base_revision !== "string" || !isObject(d.env) || !Array.isArray(d.command) || !d.command.every((a) => typeof a === "string")) continue
    out.push({
      call: call.id, id: d.id, name: d.name, command: d.command as string[], folder: d.folder, mode: d.mode, baseRevision: d.base_revision,
      env: Object.fromEntries(Object.entries(d.env).map(([name, value]) => [name, String(value)])),
    })
  }
  return out
}

const DONE: Partial<Record<DraftOutcome, string>> = {
  saved: "Enregistré depuis cette page.",
  dismissed: "Écarté : rien n’a été changé.",
  unknown: "Envoyé sans réponse lisible : il n’est pas renvoyé. Vérifiez dans Administration › Agents extérieurs.",
}
const STATE: Partial<Record<DraftOutcome, string>> = { saved: "Enregistré", dismissed: "Écarté", unknown: "Résultat inconnu" }

/** One proposed agent: the whole command to read, to correct, to try, then to save or refuse. */
export function AcpDraftSheet({ draft, conversation, onClose, onUnauthorized }: {
  draft: AcpDraft
  conversation: string
  onClose: () => void
  onUnauthorized: () => void
}) {
  const outcome = outcomeOf(useDraftOutcomes(), conversation, draft.call)
  const [present, setPresent] = useState<{ revision: string; ids: string[] } | { error: string } | null>(null)
  const [base, setBase] = useState(draft.baseRevision)
  const [id, setId] = useState(draft.id)
  const [replace, setReplace] = useState(false)
  const [notice, setNotice] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  const read = useCallback(async () => {
    try {
      const state = await acpRequest()
      setPresent({ revision: state.revision, ids: state.agents.map((a) => a.id) })
      return state.revision
    } catch (e) {
      if (e instanceof AcpError && e.status === 401) onUnauthorized()
      else setPresent({ error: acpRefusal(e) })
      return null
    }
  }, [onUnauthorized])
  useEffect(() => { void read() }, [read])

  const known = present !== null && !("error" in present)
  const stale = known && present.revision !== base
  const exists = known && present.ids.includes(id)

  const save = async (agent: AcpDeclared) => {
    const taken = known && present.ids.includes(agent.id)
    if (taken && !replace) return setNotice(`Un agent « ${agent.id} » est déjà déclaré : cochez « Remplacer » pour l’écraser.`)
    setBusy(true)
    setNotice(null)
    const { name, command, folder, env, mode } = agent
    try {
      await acpRequest(taken ? "PUT" : "POST", taken ? agent.id : undefined, { revision: base, agent: { id: agent.id, name, command, folder, env, mode } })
      record(conversation, draft.call, "saved")
    } catch (e) {
      if (e instanceof AcpError && e.status === 401) onUnauthorized()
      else if (e instanceof AcpError && e.status < 500) {
        if (e.code === "acp_changed" || e.code === "acp_exists") void read()
        setNotice(`Rien n’a été enregistré. ${acpRefusal(e)}`)
      } else record(conversation, draft.call, "unknown") // It may have happened: never sent again from here.
    } finally { setBusy(false) }
  }

  const again = async () => {
    const revision = await read()
    if (revision) { setBase(revision); setNotice(null) }
  }

  return (
    <Sheet open onOpenChange={(open) => { if (!open) onClose() }}>
      <SheetContent side="right" showCloseButton={false} data-section="acp-draft-sheet" className="w-[min(32rem,100vw)] gap-0 overflow-auto bg-background p-0 sm:max-w-[32rem]">
        <SheetHeader className="flex-row items-center justify-between border-b py-1 pr-1.5 pl-4">
          <SheetTitle className="font-semibold [overflow-wrap:anywhere]">{typo(`Agent extérieur proposé : ${draft.id}`)}</SheetTitle>
          <SheetClose render={<Button variant="ghost" size="icon" aria-label="Fermer" />}><XIcon aria-hidden /></SheetClose>
        </SheetHeader>
        <article data-acp-draft-call={draft.call} className="flex min-w-0 flex-col gap-3 p-4">
          <p className="m-0 text-meta text-muted-foreground">{typo("Préparé par le Coordinateur. Rien n’est lancé ni enregistré tant que vous n’appuyez pas vous-même.")}</p>
          <p className="m-0 text-meta text-warn">{typo(LIMITS)}</p>
          {outcome ? <p role="status" className="m-0 text-muted-foreground">{typo(DONE[outcome] ?? "")}</p> : <>
            {present && "error" in present && <p role="alert" className="m-0 text-meta text-destructive">{typo(present.error)}</p>}
            <AgentForm initial={draft} label={`Agent ${draft.id}`} busy={busy} saveDisabled={!known || stale} onUnauthorized={onUnauthorized} onSave={(agent) => void save(agent)}
              onId={(typed) => { setId(typed); setReplace(false); setNotice(null) }}>
              {{
                before: <>
                  {stale && <div role="alert" className="flex flex-wrap items-center gap-2 text-meta text-warn">
                    <span>{typo("Les agents ont changé depuis cette proposition.")}</span>
                    <Button type="button" size="sm" variant="outline" onClick={() => void again()}>Préparer à nouveau</Button>
                  </div>}
                  {exists && <label className="flex items-start gap-2 text-warn pointer-coarse:min-h-11">
                    <input type="checkbox" className="mt-1" checked={replace} onChange={() => setReplace(!replace)} />
                    {typo("Remplacer l’agent déjà déclaré sous cet identifiant")}
                  </label>}
                  {notice && <p role="alert" className="m-0 text-destructive">{typo(notice)}</p>}
                </>,
                after: <Button type="button" variant="outline" className="pointer-coarse:min-h-11" onClick={() => { record(conversation, draft.call, "dismissed"); onClose() }}>Écarter</Button>,
              }}
            </AgentForm>
          </>}
        </article>
      </SheetContent>
    </Sheet>
  )
}

/** A draft in the conversation's context, opening its sheet; done ones say what became of them. */
export function AcpDraftItem({ draft, outcome, onOpen }: { draft: AcpDraft; outcome: DraftOutcome | undefined; onOpen: () => void }) {
  return (
    <button type="button" data-acp-draft-call={draft.call} onClick={onOpen}
      className="flex w-full items-start gap-2 rounded-lg border bg-card p-2.5 text-left text-foreground hover:border-foreground/30">
      <RobotIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-warn" />
      <div className="min-w-0">
        <div className="font-medium [overflow-wrap:anywhere]">{typo(`Agent extérieur proposé : ${draft.id}`)}</div>
        <div className="text-muted-foreground">{typo((outcome && STATE[outcome]) ?? "À relire")}</div>
      </div>
    </button>
  )
}
