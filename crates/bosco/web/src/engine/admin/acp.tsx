import { useCallback, useEffect, useState } from "react"
import { ArrowClockwiseIcon, RobotIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Callout, Loading } from "../../ui"
import { acpRequest, type AcpAgent, type AcpDeclared, type AcpState } from "./acp-api"
import { EngineError, type Method } from "../api"
import { acpRefusal, AgentForm, Argv, FailedTry, LIMITS, triedLine } from "./acp-form"
import { visible } from "./mcp"
import { EmptyState, Hint, PageHead, type Notify } from "./parts"

const BLANK: AcpDeclared = { id: "", name: "", command: [""], folder: "", env: {}, mode: "bypass" }

/** The mode the agent will be in, as far as the latest try can tell. */
function modeLine({ mode, tried, failed }: AcpAgent): string {
  if (mode === "own") return "le sien"
  // A try that needs a sign-in opened no session: it says nothing of the modes.
  if (mode === "bypass" && !failed && tried && !tried.bypass && !tried.sign_in_needed) return "le sien (bypass demandé, non proposé par cet agent)"
  return mode
}

/** The outside agents (ACP) the owner declares: list, add, edit and try, pause, remove. */
export function AcpScreen({ onSignedOut, notify }: { onSignedOut: () => void; notify: Notify }) {
  const [state, setState] = useState<AcpState>()
  /** The id being edited, `""` for a new one. */
  const [edit, setEdit] = useState<string | null>(null)
  const [removing, setRemoving] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  const failed = useCallback((e: unknown) => {
    if (e instanceof EngineError && e.status === 401) onSignedOut()
    else setError(acpRefusal(e))
  }, [onSignedOut])

  const load = useCallback(() => {
    setState(undefined)
    setEdit(null)
    setRemoving(null)
    setError(null)
    void acpRequest().then(setState, failed)
  }, [failed])
  useEffect(load, [load])

  async function send(method: Method, id: string | undefined, body: object) {
    if (!state || busy) return
    setBusy(true)
    setError(null)
    setRemoving(null)
    try {
      setState(await acpRequest(method, id, { revision: state.revision, ...body }))
      setEdit(null)
      notify({ tone: "ok", text: "Enregistré." })
    } catch (e) { failed(e) } finally { setBusy(false) }
  }

  const form = (agent?: AcpAgent) => (
    <AgentForm key={agent?.id ?? ""} initial={agent ?? BLANK} existing={agent} busy={busy} onUnauthorized={onSignedOut}
      label={agent ? `Modifier ${agent.id}` : "Nouvel agent extérieur"}
      onSave={(declared) => void send(agent ? "PUT" : "POST", agent?.id, {
        agent: { id: declared.id, name: declared.name, command: declared.command, folder: declared.folder, env: declared.env, mode: declared.mode },
      })}>
      {{ after: <Button type="button" variant="outline" className="pointer-coarse:min-h-11" onClick={load}>Annuler la saisie</Button> }}
    </AgentForm>
  )

  return (
    <div className="flex min-w-0 flex-col gap-4" data-screen-panel="acp" data-section="admin-acp">
      <PageHead title="Agents extérieurs" sub="Des agents de code, par exemple nav, pilotés par ACP, sur la machine de Bosco ou par SSH." />
      <Hint>{LIMITS}</Hint>
      {error && <div role="alert"><Callout tone="bad">
        <p className="m-0">{error}</p>
        <Button size="sm" variant="outline" className="mt-1" onClick={load}><ArrowClockwiseIcon aria-hidden />Recharger la liste</Button>
      </Callout></div>}
      {!state && !error && <Loading rows={2} label="Agents extérieurs" />}
      {state && <>
        <div><Button size="sm" disabled={busy || edit !== null} onClick={() => { setError(null); setEdit("") }}>Ajouter un agent</Button></div>
        {edit === "" && form()}
        {state.agents.length === 0 && <EmptyState icon={<RobotIcon aria-hidden />} title="Aucun agent extérieur déclaré">Déclarez-en un, ou demandez à Bosco de vous le proposer.</EmptyState>}
        <ul aria-label="Agents déclarés" className="m-0 flex list-none flex-col gap-3 p-0">{state.agents.map((agent) => (
          <li key={agent.id} data-acp-agent={agent.id} className="flex min-w-0 flex-col gap-2 rounded-xl border bg-card px-4 py-3">
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
              <span className="min-w-0 flex-1 basis-40 font-medium [overflow-wrap:anywhere]">{agent.name} <code className="font-mono text-meta text-muted-foreground">{agent.id}</code></span>
              <label className="flex items-center gap-2 pointer-coarse:min-h-11">
                <input type="checkbox" role="switch" aria-label={`Activer ${agent.id}`} checked={agent.enabled} disabled={busy || edit !== null}
                  onChange={() => void send("PATCH", agent.id, { enabled: !agent.enabled })} />
                {agent.enabled ? "Activé" : "En pause"}
              </label>
            </div>
            {edit === agent.id ? form(agent) : <>
              <Argv command={agent.command} />
              <span className="text-meta [overflow-wrap:anywhere]">Dossier : {visible(agent.folder)}</span>
              {Object.keys(agent.env).length > 0 && <span className="text-meta [overflow-wrap:anywhere]">Variables : {Object.entries(agent.env).map(([key, value]) => `${key}=${value}`).join(", ")}</span>}
              <span className="text-meta">Mode : {modeLine(agent)}</span>
              {agent.failed ? <FailedTry failed={agent.failed} /> : <span className="text-meta text-muted-foreground [overflow-wrap:anywhere]">{triedLine(agent.tried)}</span>}
              <div className="flex flex-wrap gap-2">
                <Button size="sm" variant="outline" disabled={busy || edit !== null} aria-label={`Modifier ${agent.id}`} onClick={() => { setError(null); setEdit(agent.id) }}>Modifier</Button>
                <Button size="sm" variant="ghost" disabled={busy || edit !== null} aria-label={`Supprimer ${agent.id}`} onClick={() => setRemoving(agent.id)}>Supprimer</Button>
              </div>
              {removing === agent.id && <div role="alertdialog" aria-label={`Supprimer ${agent.id} ?`}><Callout tone="warn" title={`Supprimer ${agent.id} ?`}>
                <p className="m-0">Sa déclaration est effacée. Les secrets enregistrés sont conservés.</p>
                <div className="mt-2 flex flex-wrap gap-2">
                  <Button size="sm" variant="destructive" onClick={() => void send("DELETE", agent.id, {})}>Supprimer</Button>
                  <Button size="sm" variant="outline" onClick={() => setRemoving(null)}>Annuler</Button>
                </div>
              </Callout></div>}
            </>}
          </li>
        ))}</ul>
      </>}
    </div>
  )
}
