import { useCallback, useEffect, useState, type ReactNode } from "react"
import { Button } from "@/components/ui/button"
import { Callout, Loading } from "../../ui"
import { EngineError } from "../api"
import { agentToolWords } from "../definition"
import { FoldSummary, Group, Hint, PageHead, ReadError, type Notify } from "./parts"
import { getRights, withdrawRule, withdrawWaiver, withdrawWorkflowRight, type Rights, type RuleGrant, type WorkflowRight } from "./rights-api"
import { toolWords } from "../workflow-tool-text"
import { dangerFr } from "../chat-words"
import { describe } from "./shared"
import { momentFr } from "../owner-zone"

const ORIGIN: Record<string, string> = {
  always: "par « Toujours » à une question",
  manual: "ajoutée à la main (commande de permissions)",
  flow: "par un flux de décision",
}

const when = (at: number) => momentFr(new Date(at).toISOString())
const ruleKey = (rule: RuleGrant) => `rule-${rule.id}`
const rightKey = (right: WorkflowRight) => `${right.kind}-${right.workflow}-${right.target}`
const named = (names: string[]) => names.map((name) => `« ${name} »`).join(", ")

/** Who a rule reaches: the heading it is listed under. */
const reached = (rule: RuleGrant) =>
  rule.scope === "everyone" ? "Tous les personas" : rule.personas.join(", ") || "Aucun persona servi"

/** A rule in words: a kind of dangerous action, or the tool and the pattern it lets through. */
const ruleWords = (rule: RuleGrant) =>
  rule.action === "danger" ? `actions à risque : ${dangerFr(rule.pattern)}` : `${rule.action} « ${rule.pattern} »`

function ruleScope(rule: RuleGrant): string {
  const who = rule.personas.join(", ") || "aucun persona servi"
  if (rule.scope === "everyone") return "tous les personas"
  if (rule.scope === "persona_folder") return `${who}, dans son dossier ${rule.folder ?? ""}`
  if (rule.scope === "folder") return `toute persona travaillant dans ${rule.folder ?? "ce dossier"} (${who})`
  return who
}

/** What a standing word leaves free of an address. */
const free = (target: string) =>
  !target.startsWith("l’adresse ") ? ""
    : target.includes("*") ? " Chaque * désigne n’importe quel élément à cette place ; les paramètres après « ? » sont libres." : " Les paramètres après « ? » sont libres."

/** How a withdrawn workflow right comes back: only by the owner's approval of a proposal naming it. */
const GIVE_BACK = "Pour redonner ce droit : demandez à Bosco une nouvelle version du workflow (ou revenez à une ancienne sur sa page), puis acceptez la proposition qui nomme ce droit. Rien d’autre ne le rend."

/** What stops working once a workflow's right is withdrawn. */
function consequence(right: WorkflowRight): ReactNode {
  const active = right.state === "enabled"
  const subject = `${active ? "Le workflow actif" : "Le workflow (inactif)"} « ${right.workflow} »`
  const runs = right.unfinished_runs
  return (
    <>
      {right.kind === "tool" ? (
        <p className="m-0">
          {subject} ne pourra plus appeler {toolWords(right.target)}.
          {right.steps?.length ? ` Ses étapes ${named(right.steps)} échoueront (« droit retiré »).` : " Ses prochains appels seront refusés."}
          {runs > 0 && ` ${runs} ${runs === 1 ? "exécution non terminée sera refusée" : "exécutions non terminées seront refusées"} en arrivant à cet appel.`}
        </p>
      ) : (
        <p className="m-0">
          {right.target} ne pourra plus lancer le workflow « {right.workflow} »{right.pinned ? ", ni par son outil épinglé" : ""} : ses prochains appels seront refusés.
          Les exécutions de « {right.workflow} » déjà lancées continuent.
        </p>
      )}
      {right.callers?.map((caller) => (
        <p key={caller.workflow} className="m-0">
          Le workflow actif « {caller.workflow} » l’appelle aussi, exécutions en cours comprises dès leur prochain appel.
          {caller.call_steps.length > 0 && ` Ses étapes ${named(caller.call_steps)} échoueront.`}
          {caller.agent_steps.length > 0 && ` Ses étapes d’agent ${named(caller.agent_steps)} n’auront plus cet outil.`}
        </p>
      ))}
      <p className="m-0">Un appel déjà envoyé n’est pas annulé. {GIVE_BACK}</p>
    </>
  )
}

function ruleConsequence(rule: RuleGrant, rules: RuleGrant[]): ReactNode {
  const covering = rules.filter((other) => rule.covered_by?.includes(other.id))
  return (
    <>
      {(rule.scope === "everyone" || rule.personas.length > 1) && (
        <p className="m-0">Cette règle est partagée : elle est retirée pour tous les personas qu’elle atteint : {rule.personas.join(", ") || "aucun servi"}.</p>
      )}
      {covering.length > 0 && (
        <p className="m-0">
          Une autre règle active couvre la même action et peut encore autoriser l’appel : {covering.map(ruleWords).join(", ")}.
        </p>
      )}
      <p className="m-0">
        {rule.action === "danger"
          ? `Dès la prochaine action de ce genre (${dangerFr(rule.pattern)}), cette règle ne la laissera plus passer : Bosco vous la demandera, sauf si un modèle « Décision » est réglé et juge que votre message la demande. Dans une tâche, sans vous, elle sera refusée.`
          : `Dès le prochain appel, ${ruleWords(rule)} ne sera plus autorisé d’office par cette règle : le contrôle des permissions le jugera de nouveau et peut vous poser la question.`}
      </p>
      {rule.affects.length > 0 && (
        <p className="m-0">Une exécution sans vous ne peut pas répondre à une question : {named(rule.affects)} peut échouer à l’étape qui utilise cet outil.</p>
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
export function RightsScreen({ notify }: { notify: Notify }) {
  const [rights, setRights] = useState<Rights | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [confirming, setConfirming] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  const read = useCallback(async () => {
    setError(null)
    try {
      setRights(await getRights())
    } catch (failure) {
      setRights(null)
      setError(describe(failure))
    }
  }, [])

  useEffect(() => { void read() }, [read])

  const run = async (withdraw: () => Promise<void>, done: string) => {
    if (busy) return
    setBusy(true)
    notify(null)
    try {
      await withdraw()
      notify({ tone: "ok", text: done })
    } catch (failure) {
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
    <Right key={ruleKey(item)} {...controls(ruleKey(item))} confirm={() => void run(() => withdrawRule(item.id),
      "Règle retirée. Une autre règle peut encore autoriser l’appel ; sinon le contrôle des permissions le juge de nouveau et peut vous poser la question.")}
      label={`Retirer la règle ${item.action === "danger" ? dangerFr(item.pattern) : `${item.action} ${item.pattern}`}`}
      title={item.action === "danger"
        ? `Actions à risque : ${dangerFr(item.pattern)}`
        : <><code className="font-mono">{item.action}</code> : <code className="font-mono">{item.pattern}</code>{item.pattern === "*" && " (tous les usages)"}</>}
      facts={<>Portée : {ruleScope(item)}. Accordé le {momentFr(item.created_at)} {ORIGIN[item.origin] ?? item.origin}.{" "}
        {item.last_used_at ? `Dernier usage enregistré : ${momentFr(item.last_used_at)}.` : "Aucun usage enregistré."}</>}
      warning={ruleConsequence(item, rights?.rules ?? [])} />
  )

  const given = (item: WorkflowRight) =>
    `${item.approved_at === undefined ? "Accordé" : `Accordé le ${when(item.approved_at)}`} par votre accord sur une proposition du workflow (version ${item.version} active).`

  const workflowRight = (item: WorkflowRight) => (
    <Right key={rightKey(item)} {...controls(rightKey(item))} confirm={() => void run(() => withdrawWorkflowRight(item), "Droit retiré : le refus vaut dès le prochain appel.")}
      label={item.kind === "tool" ? `Retirer l’outil ${item.target} au workflow ${item.workflow}` : `Retirer à ${item.target} l’exécution de ${item.workflow}`}
      title={item.kind === "tool"
        ? <>{item.workflow} : appeler <code className="font-mono">{toolWords(item.target)}</code></>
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
      <PageHead title="Droits" sub="Ce que vous avez autorisé au-delà de la définition des personas. Cette vue retire des droits, elle n’en donne jamais." />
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
          {personas.length === 0 && <p className="m-0 text-muted-foreground">Aucun droit accordé à un persona.</p>}
          {personas.map((persona) => (
            <Group key={persona} title={persona}>
              <ul className="m-0 flex list-none flex-col divide-y p-0">
                {rights.rules.filter((item) => reached(item) === persona).map(rule)}
                {executes.filter((item) => item.target === persona).map(workflowRight)}
              </ul>
            </Group>
          ))}
          <h2 className="m-0 font-heading text-lead font-semibold">Par workflow</h2>
          {workflows.length === 0 && rights.agent_tools.length === 0 && <p className="m-0 text-muted-foreground">Aucun workflow ne détient de droit sur un outil.</p>}
          {workflows.map((workflow) => (
            <Group key={workflow} title={workflow}>
              <ul className="m-0 flex list-none flex-col divide-y p-0">{tools.filter((item) => item.workflow === workflow).map(workflowRight)}</ul>
            </Group>
          ))}
          {rights.agent_tools.length > 0 && (
            <section aria-label="Outils des étapes d’agent" className="flex min-w-0 flex-col gap-2">
              <h2 className="m-0 font-heading text-lead font-semibold">Outils des étapes d’agent</h2>
              <p className="m-0">
                Accordés avec la version approuvée du workflow : cette vue ne peut pas les retirer. Pour les arrêter, mettez le workflow en pause
                depuis sa page, ou approuvez une version sans ces outils. Dans les deux cas, une exécution déjà commencée continue avec les outils de sa version.
              </p>
              <ul className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0">
                {rights.agent_tools.map((item) => (
                  <li key={`${item.workflow}-${item.version}-${item.step}`} className="px-4 py-2.5 [overflow-wrap:anywhere]">
                    <p className="m-0 font-medium"><a className="text-info" href={`#workflows/${encodeURIComponent(item.workflow)}`}>{item.workflow}</a>, étape {item.step} : {item.tools.map(agentToolWords).join(", ")}</p>
                    <p className="m-0 text-meta text-muted-foreground">
                      {item.approved_at === undefined ? "Accordé" : `Accordé le ${when(item.approved_at)}`} avec la version {item.version}
                      {item.active ? " (active)" : " (ancienne, encore utilisée par une exécution)"}.{item.persona ? ` Persona : ${item.persona}.` : ""}{item.state === "enabled" ? "" : " Workflow inactif."}
                    </p>
                  </li>
                ))}
              </ul>
            </section>
          )}
          <h2 className="m-0 font-heading text-lead font-semibold">Boutons qui envoient sans demander</h2>
          {rights.apps.length === 0 && <p className="m-0 text-muted-foreground">Aucun : chaque bouton qui agit à l’extérieur vous demande avant d’envoyer.</p>}
          {rights.apps.length > 0 && (
            <ul className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0">
              {rights.apps.map((item) => {
                const id = `waiver-${item.id}`
                return (
                  <Right key={id} {...controls(id)} confirm={() => void run(() => withdrawWaiver(item.id),
                    // The button may hold another of these: only this destination asks again.
                    `Droit retiré pour ${item.target} : le bouton vous demandera avant d’envoyer là.`)}
                    label={`Retirer « Ne plus demander » au bouton ${item.button} de ${item.title} pour ${item.target}`}
                    title={<>{item.title} : bouton « {item.button} », vers {item.target}</>}
                    facts={<>Coché « Ne plus demander » le {when(item.granted_at)}.{free(item.target)}</>}
                    warning={<p className="m-0">Ce bouton vous montrera de nouveau le contenu avant d’envoyer à {item.target}. Ce qui est déjà parti n’est pas annulé.</p>} />
                )
              })}
            </ul>
          )}
          {withdrawn.length > 0 && (
            <details>
              <FoldSummary>Droits retirés ({withdrawn.length})</FoldSummary>
              <p className="m-0 mt-2">{GIVE_BACK}</p>
              <ul className="m-0 mt-2 flex list-none flex-col gap-1.5 p-0">
                {withdrawn.map((item) => (
                  <li key={rightKey(item)} data-right={rightKey(item)} className="[overflow-wrap:anywhere]">
                    {item.kind === "tool" ? `${item.workflow} : appeler ${toolWords(item.target)}` : `${item.target} : lancer ${item.workflow}`}. Retiré le {when(item.withdrawn_at!)}.
                  </li>
                ))}
              </ul>
            </details>
          )}
          <Hint>
            Les réponses « Une fois » ne laissent aucun droit. Les règles qui refusent ou qui demandent ne sont pas listées : les retirer élargirait les droits.
            Les outils de la définition d’un persona se modifient sur sa page.
          </Hint>
        </>
      )}
    </div>
  )
}
