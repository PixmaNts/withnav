import { useCallback, useEffect, useState } from "react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Loading } from "../../ui"
import { EngineError, getWebhookStatus, stopWebhook, type WebhookStatus } from "../api"
import { createWebhookSource, type WebhookCreated } from "../admin-api"
import { FoldSummary, Group } from "./parts"
import { describe } from "./shared"

const STATE: Record<string, string> = {
  unprovisioned: "Aucune source : aucun événement webhook n’est reçu.",
  stopped: "Source arrêtée : aucun événement n’est accepté. Pour la remettre en service : un nouveau jeton, rattaché à un nouveau workflow que vous devrez approuver.",
  awaiting_approval: "En attente : le workflow n’est pas encore approuvé, les événements sont refusés.",
  listener_ineligible: "Source créée, mais ce serveur ne reçoit pas les événements.",
  accepting: "Source active : les événements sont acceptés.",
}

const REFUSED: Record<string, string> = {
  workflow_exists: "Ce workflow existe déjà : un jeton ne se rattache qu’à un nouveau workflow. Choisissez un autre identifiant.",
  webhook_exists: "Une source existe déjà : rechargez la page.",
  generation_changed: "La source a changé depuis votre lecture : rechargez la page.",
}

/** The address a sender posts to. It is served only on a loopback listener, the one this page is open on. */
function address(path: string, served: boolean) {
  return served ? `${window.location.origin}${path}` : path
}

function HowToCall({ url }: { url: string }) {
  const example = `curl -X POST ${url} \\
  -H "Authorization: Bearer $WEBHOOK_TOKEN" \\
  -H "Content-Type: application/json" \\
  -d '{"id":"evenement-1","kind":"webhook.wake@1","occurred":"2026-01-15T10:00:00+01:00","payload":{}}'`
  return (
    <details>
      <FoldSummary>Comment l’appeler</FoldSummary>
      <p className="m-0 mt-2 text-meta text-muted-foreground">
        Adresse : <code className="font-mono [overflow-wrap:anywhere]">{url}</code>. Depuis cette machine seulement. Chaque événement a un
        <code className="font-mono"> id </code> différent ; il ne transporte aucune donnée.
      </p>
      <pre data-webhook-example className="m-0 mt-2 overflow-x-auto rounded-lg bg-muted p-3 font-mono text-meta">{example}</pre>
    </details>
  )
}

/**
 * The webhook source: create it, replace its token, stop it. The token is shown once, in the answer
 * that created it, and kept nowhere in the page once dismissed. A replacement needs a new workflow
 * and its approval, because a source is never rebound to an existing workflow.
 */
export function WebhookSetup({ onSignedOut }: { onSignedOut: () => void }) {
  const [state, setState] = useState<WebhookStatus | null>(null)
  const [created, setCreated] = useState<WebhookCreated | null>(null)
  const [workflow, setWorkflow] = useState("")
  const [confirmed, setConfirmed] = useState(false)
  const [busy, setBusy] = useState(false)
  const [failure, setFailure] = useState<string | null>(null)

  const failed = useCallback((error: unknown, prefix: string) => {
    if (error instanceof EngineError && error.status === 401) onSignedOut()
    else setFailure(REFUSED[error instanceof EngineError ? error.code ?? "" : ""] ?? `${prefix} : ${describe(error)}`)
  }, [onSignedOut])

  const read = useCallback(async () => {
    try {
      setState(await getWebhookStatus())
    } catch (error) {
      failed(error, "Lecture impossible")
    }
  }, [failed])

  useEffect(() => { void read() }, [read])

  const source = state?.webhook
  const run = async (action: () => Promise<void>, lost: string) => {
    setBusy(true)
    setFailure(null)
    try {
      await action()
      await read()
    } catch (error) {
      // A lost reply proves nothing either way: say so, and read what the server holds now.
      if (error instanceof EngineError && error.unknown) {
        setFailure(lost)
        setConfirmed(false)
        await read()
      } else failed(error, "Rien n’a été fait")
    } finally {
      setBusy(false)
    }
  }
  const create = () => run(async () => {
    setCreated(await createWebhookSource(workflow.trim(), source ? source.generation : null))
    setWorkflow("")
    setConfirmed(false)
  }, "Issue inconnue : la réponse s’est perdue, le jeton a peut-être été créé sans avoir été affiché. L’état vient d’être relu ; si la génération a changé, remplacez le jeton pour en obtenir un nouveau.")
  const stop = () => {
    if (!source || !window.confirm("Arrêter cette source webhook ? Les exécutions déjà admises pourront se terminer.")) return
    void run(() => stopWebhook(source.generation), "Issue inconnue : la réponse s’est perdue, la source est peut-être arrêtée. L’état vient d’être relu.")
  }

  return (
    <Group title="Source webhook" help="Permet à un programme de cette machine de réveiller un workflow." data-section="admin-webhook">
      <div className="flex flex-col gap-3 px-4 py-3">
        {!state && !failure && <Loading rows={2} label="Source webhook" />}
        {failure && <p role="alert" className="m-0 text-destructive">{failure}</p>}
        {state && (
          <>
            <p className="m-0" data-webhook-status={state.status}>{STATE[state.status] ?? "État de la source inconnu."}</p>
            {!state.listener_eligible && (
              <p className="m-0 text-meta">
                La route <code className="font-mono">/api/v1/events</code> n’est pas servie : ce serveur écoute au-delà de la boucle locale
                ou derrière une adresse publique. Pour la servir, lancez <code className="font-mono [overflow-wrap:anywhere]">bosco serve
                --listen 127.0.0.1:8711</code> sans <code className="font-mono">--public-origin</code>, et laissez vide le
                réglage « Adresse publique ».
              </p>
            )}
            {source && (
              <p className="m-0 text-meta text-muted-foreground">
                Workflow {source.workflow}, génération {source.generation}, {source.approved ? "approuvé" : "non approuvé"}.
              </p>
            )}
            {created && (
              <div data-webhook-token className="flex flex-col gap-2 rounded-lg border border-warn/50 bg-warn/6 p-3">
                <p className="m-0 font-medium">Copiez ce jeton maintenant : il ne sera plus affiché.</p>
                <code className="font-mono [overflow-wrap:anywhere] select-all">{created.token}</code>
                <p className="m-0 text-meta">
                  Ensuite, demandez au Coordinateur : « Propose le workflow {created.workflow}, abonné à webhook.wake@1 de la source webhook,
                  génération {created.generation} », puis acceptez la proposition.
                </p>
                <div><Button size="sm" variant="outline" onClick={() => setCreated(null)}>J’ai copié le jeton</Button></div>
              </div>
            )}
            <HowToCall url={address("/api/v1/events", state.listener_eligible)} />
            <Field>
              <FieldLabel htmlFor="webhook-workflow">Identifiant du nouveau workflow</FieldLabel>
              <Input id="webhook-workflow" value={workflow} placeholder="relance-webhook" autoComplete="off" spellCheck={false}
                onChange={(event: { target: { value: string } }) => { setFailure(null); setWorkflow(event.target.value) }} />
              <p className="m-0 text-meta text-muted-foreground">Sans espace. Ce workflow ne doit pas encore exister.</p>
            </Field>
            {source && (
              <label className="flex items-center gap-2 text-sm pointer-coarse:min-h-11">
                <input type="checkbox" checked={confirmed} onChange={(event) => setConfirmed(event.target.checked)} />
                Je confirme le remplacement. L’ancien jeton et l’approbation actuelle cesseront de valoir.
              </label>
            )}
            <div className="flex flex-wrap gap-2">
              <Button size="sm" disabled={busy || !workflow.trim() || (source !== undefined && !confirmed)} onClick={() => void create()}>
                {source ? "Remplacer le jeton" : "Créer la source"}
              </Button>
              {source && source.state === "active" && <Button size="sm" variant="outline" disabled={busy} onClick={stop}>Arrêter la source</Button>}
            </div>
          </>
        )}
      </div>
    </Group>
  )
}
