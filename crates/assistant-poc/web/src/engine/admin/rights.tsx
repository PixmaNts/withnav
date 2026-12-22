import { useCallback, useEffect, useState, type ReactNode } from "react"
import { Button } from "@/components/ui/button"
import { Callout, Loading } from "../../ui"
import { EngineError } from "../api"
import { FoldSummary, Group, Hint, PageHead, ReadError, type Notify } from "./parts"
import { getRights, withdrawRule, withdrawWorkflowRight, type Rights, type RuleGrant, type WorkflowRight } from "./rights-api"
import { dateLabel, describe } from "./shared"

const ORIGIN: Record<string, string> = {
  always: "par « Toujours » sur une carte",
  manual: "ajoutée à la main (commande de permissions)",
  flow: "par un flux de décision",
}

const when = (at: number) => dateLabel(new Date(at).toISOString())
const ruleKey = (rule: RuleGrant) => `rule-${rule.id}`
const rightKey = (right: WorkflowRight) => `${right.kind}-${right.workflow}-${right.target}`
const named = (names: string[]) => names.map((name) => `« ${name} »`).join(", ")

/** Who a rule reaches: the heading it is listed under. */
const reached = (rule: RuleGrant) =>
  rule.scope === "everyone" ? "Toutes les personas" : rule.personas.join(", ") || "Aucune persona servie"

function ruleScope(rule: RuleGrant): string {
  const who = rule.personas.join(", ") || "aucune persona servie"
  if (rule.scope === "everyone") return "toutes les personas"
  if (rule.scope === "persona_folder") return `${who}, dans son dossier ${rule.folder ?? ""}`
  if (rule.scope === "folder") return `toute persona travaillant dans ${rule.folder ?? "ce dossier"} (${who})`
  return who
}

/** How a withdrawn workflow right comes back: only by the owner's approval of a card naming it. */
const GIVE_BACK = "Pour redonner ce droit : demandez au Coordinateur une nouvelle version du workflow (ou revenez à une ancienne sur sa page), puis approuvez une carte qui nomme ce droit. Rien d’autre ne le rend."

/** What stops working once a workflow's right is withdrawn. */
function consequence(right: WorkflowRight): ReactNode {
  const active = right.state === "enabled"
  const subject = `${active ? "Le workflow actif" : "Le workflow (inactif)"} « ${right.workflow} »`
  const runs = right.unfinished_runs
  return (
    <>
      {right.kind === "tool" ? (
        <p className="m-0">
          {subject} ne pourra plus appeler {right.target}.
          {right.steps?.length ? ` Ses étapes ${named(right.steps)} échoueront (« droit retiré »).` : " Ses prochains appels seront refusés."}
          {runs > 0 && ` ${runs} ${runs === 1 ? "exécution non terminée sera refusée" : "exécutions non terminées seront refusées"} en arrivant à cet appel.`}
        </p>
      ) : (
        <p className="m-0">
          {right.target} ne pourra plus lancer le workflow « {right.workflow} »{right.pinned ? ", ni par son outil épinglé" : ""} : ses prochains appels seront refusés.
          Les exécutions déjà lancées continuent.
        </p>
      )}
      <p className="m-0">Un appel déjà envoyé n’est pas annulé. {GIVE_BACK}</p>
    </>
  )
}

function ruleConsequence(rule: RuleGrant): ReactNode {
  return (
    <>
      <p className="m-0">
        Dès le prochain appel, {rule.action} « {rule.pattern} » ne sera plus autorisé d’office par cette règle : le contrôle des permissions le jugera
        de nouveau et peut vous demander une carte.
      </p>
      {rule.affects.length > 0 && (
        <p className="m-0">Une exécution sans vous ne peut pas répondre à une carte : {named(rule.affects)} peut échouer à son étape d’outil.</p>
      )}
      <p className="m-0">Un appel déjà lancé n’est pas annulé.</p>
    </>
  )
}

/** One granted right: what it is, and the confirmation that withdraws it. */
function Right({ id, title, label, facts, warning, confirming, busy, ask, cancel, confirm }: {
  id: string
  title: ReactNode
  label: string
  facts: ReactNode
  warning: ReactNode
  confirming: boolean
  busy: boolean
  ask: () => void
  cancel: () => void
  confirm: () => void
}) {
  return (
    <li data-right={id} className="flex flex-col gap-2 px-4 py-2.5">
      <div className="flex flex-wrap items-start gap-x-3 gap-y-1.5">
        <div className="min-w-0 flex-1 basis-56 [overflow-wrap:anywhere]">
          <p className="m-0 font-medium">{title}</p>
          <p className="m-0 text-meta text-muted-foreground">{facts}</p>
        </div>
        <Button size="sm" variant="outline" disabled={busy} aria-label={label} onClick={ask}>Retirer</Button>
      </div>
      {confirming && (
        <Callout tone="warn" title={`${label} ?`}>
          {warning}
          <div className="mt-2 flex flex-wrap gap-2">
            <Button size="sm" variant="destructive" disabled={busy} onClick={confirm}>Confirmer le retrait</Button>
            <Button size="sm" variant="outline" disabled={busy} onClick={cancel}>Annuler</Button>
          </div>
        </Callout>
      )}
    </li>
  )
}

/**
 * What the owner allowed beyond the personas' definitions, and the only thing to do about it here: take it back.
 */
export function RightsScreen({ onSignedOut, notify }: { onSignedOut: () => void; notify: Notify }) {
  const [rights, setRights] = useState<Rights | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [confirming, setConfirming] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  const read = useCallback(async () => {
    setError(null)
    try {
      setRights(await getRights())
    } catch (failure) {
      if (failure instanceof EngineError && failure.status === 401) return onSignedOut()
      setRights(null)
      setError(describe(failure))
    }
  }, [onSignedOut])

  useEffect(() => { void read() }, [read])

  const run = async (withdraw: () => Promise<void>) => {
    if (busy) return
    setBusy(true)
    notify(null)
    try {
      await withdraw()
      notify({ tone: "ok", text: "Droit retiré : le refus vaut dès le prochain appel." })
    } catch (failure) {
      if (failure instanceof EngineError && failure.status === 401) return onSignedOut()
      const text = failure instanceof EngineError && failure.unknown
        ? "Réponse perdue : on ne sait pas si le retrait a abouti. La liste relue fait foi."
        : failure instanceof EngineError && failure.status === 404
          ? "Ce droit n’est plus là : il a peut-être déjà été retiré."
          : `Retrait refusé : ${describe(failure)}.`
      notify({ tone: "bad", text })
    } finally {
      setBusy(false)
    }
    setConfirming(null)
    await read()
  }

  const controls = (id: string) => ({
    id, busy, confirming: confirming === id, ask: () => setConfirming(id), cancel: () => setConfirming(null),
  })

  const rule = (item: RuleGrant) => (
    <Right key={ruleKey(item)} {...controls(ruleKey(item))} confirm={() => void run(() => withdrawRule(item.id))}
      label={`Retirer la règle ${item.action} ${item.pattern}`}
      title={<><code className="font-mono">{item.action}</code> : <code className="font-mono">{item.pattern}</code>{item.pattern === "*" && " (tous les usages)"}</>}
      facts={<>Portée : {ruleScope(item)}. Accordé le {dateLabel(item.created_at)} {ORIGIN[item.origin] ?? item.origin}.{" "}
        {item.last_used_at ? `Dernier usage enregistré : ${dateLabel(item.last_used_at)}.` : "Aucun usage enregistré."}</>}
      warning={ruleConsequence(item)} />
  )

  const given = (item: WorkflowRight) =>
    `${item.approved_at === undefined ? "Accordé" : `Accordé le ${when(item.approved_at)}`} par votre accord sur une carte du workflow (version ${item.version} active).`

  const workflowRight = (item: WorkflowRight) => (
    <Right key={rightKey(item)} {...controls(rightKey(item))} confirm={() => void run(() => withdrawWorkflowRight(item))}
      label={item.kind === "tool" ? `Retirer l’outil ${item.target} au workflow ${item.workflow}` : `Retirer à ${item.target} l’exécution de ${item.workflow}`}
      title={item.kind === "tool"
        ? <>{item.workflow} : appeler <code className="font-mono">{item.target}</code></>
        : <>{item.target} : lancer le workflow {item.workflow}</>}
      facts={<>{given(item)}{item.steps?.length ? ` Étapes : ${item.steps.join(", ")}.` : ""}{item.pinned ? " Outil épinglé." : ""}{item.state === "enabled" ? "" : " Workflow inactif."}</>}
      warning={consequence(item)} />
  )

  const held = rights?.workflows.filter((item) => item.withdrawn_at === undefined) ?? []
  const withdrawn = rights?.workflows.filter((item) => item.withdrawn_at !== undefined) ?? []
  const executes = held.filter((item) => item.kind === "execute")
  const tools = held.filter((item) => item.kind === "tool")
  const personas = rights ? [...new Set([...rights.rules.map(reached), ...executes.map((item) => item.target)])].sort() : []
  const workflows = [...new Set(tools.map((item) => item.workflow))]

  return (
    <div className="flex min-w-0 flex-col gap-4" data-screen-panel="rights">
      <PageHead title="Droits" sub="Ce que vous avez autorisé au-delà de la définition des personas. Cet écran retire des droits, il n’en donne jamais." />
      {!rights && !error && <Loading rows={3} label="Droits" />}
      {error && <ReadError title="Impossible de lire les droits" detail={error} onRetry={() => void read()} />}
      {rights && (
        <>
          {!rights.rules_available && (
            <Callout tone="warn" title="Règles enregistrées illisibles">
              <p className="m-0">Les conversations ne sont pas servies par ce service : les règles « Toujours » ne peuvent pas être listées ni retirées ici.</p>
            </Callout>
          )}
          <h2 className="m-0 font-heading text-lead font-semibold">Par persona</h2>
          {personas.length === 0 && <p className="m-0 text-muted-foreground">Aucun droit accordé à une persona.</p>}
          {personas.map((persona) => (
            <Group key={persona} title={persona}>
              <ul className="m-0 flex list-none flex-col divide-y p-0">
                {rights.rules.filter((item) => reached(item) === persona).map(rule)}
                {executes.filter((item) => item.target === persona).map(workflowRight)}
              </ul>
            </Group>
          ))}
          <h2 className="m-0 font-heading text-lead font-semibold">Par workflow</h2>
          {workflows.length === 0 && <p className="m-0 text-muted-foreground">Aucun workflow ne détient de droit sur un outil.</p>}
          {workflows.map((workflow) => (
            <Group key={workflow} title={workflow}>
              <ul className="m-0 flex list-none flex-col divide-y p-0">{tools.filter((item) => item.workflow === workflow).map(workflowRight)}</ul>
            </Group>
          ))}
          {withdrawn.length > 0 && (
            <details>
              <FoldSummary>Droits retirés ({withdrawn.length})</FoldSummary>
              <p className="m-0 mt-2">{GIVE_BACK}</p>
              <ul className="m-0 mt-2 flex list-none flex-col gap-1.5 p-0">
                {withdrawn.map((item) => (
                  <li key={rightKey(item)} data-right={rightKey(item)} className="[overflow-wrap:anywhere]">
                    {item.kind === "tool" ? `${item.workflow} : appeler ${item.target}` : `${item.target} : lancer ${item.workflow}`}. Retiré le {when(item.withdrawn_at!)}.
                  </li>
                ))}
              </ul>
            </details>
          )}
          <Hint>
            Les réponses « Une fois » ne laissent aucun droit. Les règles qui refusent ou qui demandent ne sont pas listées : les retirer élargirait les droits.
            Les outils de la définition d’une persona se modifient sur sa page.
          </Hint>
        </>
      )}
    </div>
  )
}
