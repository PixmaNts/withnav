import { ownerZone } from "./owner-zone"
import { nameOf } from "./persona-names"
import { useState } from "react"
import { ArrowRightIcon, CheckIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Pill } from "../ui"
import { EngineError, activatable, agentAsks, agentToolActsOutside, allSteps, askSteps, callableContract, decisions, clockAt, cronSchedule, ownerDoneBinding, answerCard, getCard, mcpCalls, mcpRight, rightsCheck, seenSteps, shown, sourceCard, sourceRightsCheck, subscribesToInvoices, taskWaits, transformAsks, type AgentAsk, type CardChoice, type EngineCard, type McpCall, type TransformAsk } from "./api"
import { CallableRequest } from "./workflow-callable"
import { PersonaMark } from "./workflow-canvas"
import { taskHref } from "./task-words"
import { CreationFacts, FIND_TASKS_ROUTES, FindFacts } from "./task-step-facts"
import { WorkflowPreview } from "./workflow-simulation"
import { WorkflowTestReport } from "./workflow-test-report"
import { textCalls, textRight, toolWords, type TextCall } from "./workflow-tool-text"

/**
 * The owner's cards, as Aujourd'hui and a conversation's card sheet both show and answer them: one view, one answer
 * flow. An answer names the binding shown; a lost answer is read again by the card's id and never called refused.
 */

const describe = (e: unknown) => (e instanceof EngineError ? (e.code ?? e.message) : String(e))
const dateTimeFr = (iso: string | undefined) => {
  if (!iso) return null
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString("fr-FR", { timeZone: ownerZone(), dateStyle: "medium", timeStyle: "short" })
}

/** What a refused answer means to the owner, by the problem's code. */
const ANSWER_REFUSED: Record<string, string> = {
  card_changed: "la carte a changé depuis la dernière lecture : relisez-la avant de répondre",
  card_withdrawn: "une proposition plus récente l’a remplacée",
  card_not_pending: "elle a déjà reçu une réponse ou son échéance est passée",
  stale_base: "le workflow a changé depuis la proposition ; la carte est retirée et rien n’a été activé",
  change_invalid: "la version proposée n’est plus valide ; la carte est retirée et rien n’a été activé",
}

const CARD_STATE_FR: Record<string, string> = { pending: "en attente", approved: "approuvée", refused: "refusée", expired: "expirée", withdrawn: "retirée" }
const SURFACE_FR: Record<string, string> = { web: "depuis le web", telegram: "depuis Telegram" }
const WITHDRAWAL_FR: Record<string, string> = {
  replaced: "remplacée par une proposition plus récente", stale_base: "le workflow a changé depuis la proposition",
  invalidated: "la version proposée n’est plus valide", run_cancelled: "son exécution a été annulée",
}

/** A card's actual state in words: who answered and how, or why it was withdrawn. */
export function cardStateFr(c: EngineCard) {
  const state = CARD_STATE_FR[c.state] ?? c.state
  const details = [c.answer, c.surface && (SURFACE_FR[c.surface] ?? c.surface), c.withdrawal && (WITHDRAWAL_FR[c.withdrawal] ?? c.withdrawal)].filter(Boolean)
  return details.length > 0 ? `${state} (${details.join(", ")})` : state
}

/** The proposed definition, every line an addition: a new workflow has no previous version to compare with. */
function Additions({ text }: { text: string }) {
  return (
    <pre aria-label="Définition proposée (ajouts)" className="m-0 max-h-80 overflow-auto rounded-lg border bg-background p-3 font-mono text-meta leading-snug">
      {text.split("\n").map((line, i) => <span key={i} className="block text-ok [overflow-wrap:anywhere] whitespace-pre-wrap">+ {line}</span>)}
    </pre>
  )
}

export type DefinitionDiffLine = { kind: "same" | "add" | "remove"; text: string }

/** A readable line diff: common prefix and suffix stay context, the middle is compared by LCS when small enough. */
export function definitionDiff(before: string, after: string): DefinitionDiffLine[] {
  const a = before.split("\n"), b = after.split("\n")
  let prefix = 0
  while (prefix < a.length && prefix < b.length && a[prefix] === b[prefix]) prefix++
  let suffix = 0
  while (suffix < a.length - prefix && suffix < b.length - prefix && a[a.length - 1 - suffix] === b[b.length - 1 - suffix]) suffix++
  const head = a.slice(0, prefix).map((text): DefinitionDiffLine => ({ kind: "same", text }))
  const tail = a.slice(a.length - suffix).map((text): DefinitionDiffLine => ({ kind: "same", text }))
  const left = a.slice(prefix, a.length - suffix), right = b.slice(prefix, b.length - suffix)
  const middle: DefinitionDiffLine[] = []
  if (left.length === 0) middle.push(...right.map((text): DefinitionDiffLine => ({ kind: "add", text })))
  else if (right.length === 0) middle.push(...left.map((text): DefinitionDiffLine => ({ kind: "remove", text })))
  else if (left.length * right.length > 400_000) {
    middle.push(...left.map((text): DefinitionDiffLine => ({ kind: "remove", text })))
    middle.push(...right.map((text): DefinitionDiffLine => ({ kind: "add", text })))
  } else {
    const width = right.length + 1
    const lcs = new Int32Array((left.length + 1) * width)
    for (let i = left.length - 1; i >= 0; i--)
      for (let j = right.length - 1; j >= 0; j--)
        lcs[i * width + j] = left[i] === right[j] ? 1 + lcs[(i + 1) * width + j + 1] : Math.max(lcs[(i + 1) * width + j], lcs[i * width + j + 1])
    let i = 0, j = 0
    while (i < left.length && j < right.length) {
      if (left[i] === right[j]) { middle.push({ kind: "same", text: left[i] }); i++; j++ }
      else if (lcs[(i + 1) * width + j] >= lcs[i * width + j + 1]) { middle.push({ kind: "remove", text: left[i] }); i++ }
      else { middle.push({ kind: "add", text: right[j] }); j++ }
    }
    while (i < left.length) middle.push({ kind: "remove", text: left[i++] })
    while (j < right.length) middle.push({ kind: "add", text: right[j++] })
  }
  return [...head, ...middle, ...tail]
}

function DefinitionDiff({ before, after, baseVersion }: { before: string; after: string; baseVersion?: number }) {
  return (
    <pre aria-label="Modification proposée (différences)" className="m-0 max-h-80 overflow-auto rounded-lg border bg-background p-3 font-mono text-meta leading-snug">
      {baseVersion !== undefined && <span className="mb-1 block text-muted-foreground">{`Version actuelle v${baseVersion} → version proposée`}</span>}
      {definitionDiff(before, after).map((line, i) => (
        <span key={i} data-diff={line.kind} className={cn("block [overflow-wrap:anywhere] whitespace-pre-wrap", line.kind === "add" ? "text-ok" : line.kind === "remove" ? "text-destructive" : "text-muted-foreground")}>
          {line.kind === "add" ? "+ " : line.kind === "remove" ? "- " : "  "}{line.text}
        </span>
      ))}
    </pre>
  )
}

function rightsFr(c: NonNullable<EngineCard["change"]>) {
  if (!c.rights_delta) return "inconnus"
  const { added, removed } = c.rights_delta
  if (added.length === 0 && removed.length === 0) return "aucun"
  return [added.length > 0 && `ajoute ${added.join(", ")}`, removed.length > 0 && `retire ${removed.join(", ")}`].filter(Boolean).join(" ; ")
}

/** One MCP call as the card asks for it: the server and tool, what it sends and the fields the run keeps. */
export function McpCallFacts({ call }: { call: McpCall }) {
  return (
    <dl className="m-0 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5 text-meta">
      <dt className="text-muted-foreground">Serveur</dt><dd className="m-0 font-mono [overflow-wrap:anywhere]">{call.server}</dd>
      <dt className="text-muted-foreground">Outil</dt><dd className="m-0 font-mono [overflow-wrap:anywhere]">{call.name}</dd>
      <dt className="text-muted-foreground">Étape</dt><dd className="m-0 font-mono [overflow-wrap:anywhere]">{call.step}</dd>
      <dt className="text-muted-foreground">Envoie</dt>
      <dd className="m-0 [overflow-wrap:anywhere]">{call.arguments.length ? call.arguments.map(([name, expression]) => <span key={name} className="block"><code className="font-mono">{name}</code> = <code className="font-mono">{expression}</code></span>) : "aucun argument"}</dd>
      <dt className="text-muted-foreground">Garde</dt>
      <dd className="m-0 [overflow-wrap:anywhere]">{call.result.map(([name, type]) => <span key={name} className="block"><code className="font-mono">{call.step}.{name}</code> ({type})</span>)}</dd>
    </dl>
  )
}

/** One call whose answer is kept as text: the exact tool, what it sends, how much is kept and what a longer text does. */
export function TextCallFacts({ call }: { call: TextCall }) {
  return (
    <dl className="m-0 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5 text-meta">
      {call.server !== undefined && <><dt className="text-muted-foreground">Serveur</dt><dd className="m-0 font-mono [overflow-wrap:anywhere]">{call.server}</dd></>}
      <dt className="text-muted-foreground">Outil</dt><dd className="m-0 [overflow-wrap:anywhere]"><code className="font-mono">{call.name}</code>{call.server === undefined && " (outil natif, lecture seule)"}</dd>
      <dt className="text-muted-foreground">Étape</dt><dd className="m-0 font-mono [overflow-wrap:anywhere]">{call.step}</dd>
      <dt className="text-muted-foreground">Envoie</dt>
      <dd className="m-0 [overflow-wrap:anywhere]">{call.arguments.length ? call.arguments.map(([name, expression]) => <span key={name} className="block"><code className="font-mono">{name}</code> = <code className="font-mono">{expression}</code></span>) : "aucun argument"}</dd>
      <dt className="text-muted-foreground">Garde</dt>
      <dd className="m-0 [overflow-wrap:anywhere]"><code className="font-mono">{call.step}.text</code>, au plus {call.maxBytes} octets ; un texte plus long {call.truncates ? <>est coupé et <code className="font-mono">{call.step}.truncated</code> vaut vrai</> : "fait échouer l’étape"}</dd>
    </dl>
  )
}

/** What a native tool may do in a workflow run, where nobody can answer a question. */
export const NATIVE_LIMITS = "Un outil natif ne fait que lire et reste dans le dossier de travail du persona. Le persona doit encore l’avoir à chaque exécution. Une adresse web n’est lue que si une règle écrite l’autorise. Tout ce qui vous aurait demandé votre accord est refusé."

/** Where a `fetch` may go when nobody can be asked, in a tool step as in an agent step. */
export const FETCH_RULES = "Chaque adresse lue, redirections comprises, doit être autorisée par une règle écrite. Une adresse de votre réseau ou de cette machine n’est lue que si une règle écrite nomme exactement cet hôte, sans caractère générique."

/** What `fetch` hands over here for a page: the assistant's program holds no HTML converter. */
export const FETCH_LIMITS = "Une page HTML arrive en Markdown, ou en texte simple après une note si elle est trop grosse ou mal formée. Un fichier texte ou JSON arrive tel quel."

/** The calls of a change card whose answer is kept as text. Whether the card can be activated is [rightsCheck]'s to say. */
function TextRequest({ card }: { card: EngineCard }) {
  if (!card.change || card.change.target_kind !== "workflow") return null
  const calls = textCalls(card.change.definition)
  if (!calls.length) return null
  const persona = mcpCalls(card.change.definition)?.persona
  return (
    <section data-section="card-text-calls" aria-label="Textes lus par des outils" className="flex flex-col gap-2 rounded-lg border bg-background p-3">
      <p className="m-0 font-medium">Textes lus par des outils</p>
      {persona && <p className="m-0 flex flex-wrap items-center gap-1.5 text-meta">Au nom de <PersonaMark persona={persona} /></p>}
      <ul className="m-0 flex list-none flex-col gap-2 p-0">
        {calls.map((call) => <li key={call.step} data-text-call={textRight(call)} className="border-t pt-2 first:border-t-0 first:pt-0"><TextCallFacts call={call} /></li>)}
      </ul>
      <p className="m-0 text-meta text-muted-foreground">Ces textes viennent de l’extérieur du workflow : ils sont transmis comme des données, jamais comme des consignes.</p>
      {calls.some((call) => call.server === undefined) && <p className="m-0 text-meta text-muted-foreground">{NATIVE_LIMITS}</p>}
      {calls.some((call) => call.server === undefined && call.name === "fetch") && <p className="m-0 text-meta text-muted-foreground">{FETCH_LIMITS} {FETCH_RULES}</p>}
      {calls.some((call) => call.server !== undefined) && <p className="m-0 text-meta text-muted-foreground">{TOOL_LIMITS}</p>}
    </section>
  )
}

/** What activating a workflow that calls MCP tools does and does not allow. */
export const TOOL_LIMITS = "Activer autorise cette version à demander ces appels, rien d’autre. Cela ne donne pas l’outil au persona et ne crée aucune règle : à chaque exécution, le persona doit encore avoir l’outil et une règle écrite doit autoriser l’appel, sinon il est refusé et rien n’est envoyé. Si l’issue d’un appel est inconnue, l’exécution s’arrête et l’appel n’est jamais renvoyé."

export const TRANSFORM_LIMITS = "Le programme tourne dans le sous-ensemble Python de Monty, sans fichier, réseau, horloge, hasard non seedé ni variable d’environnement. Il n’y a pas d’isolation système complète. Une erreur ou un dépassement de limite échoue l’étape sans réessai. Les données autorisées sont les seules transmises."
const transformLimits = (limits: TransformAsk["limits"]) => `${limits.cpu_ms / 1000} s de calcul, ${limits.memory_bytes / 1_048_576} Mio de mémoire, ${limits.output_bytes / 1_048_576} Mio de résultat`

export function TransformAskFacts({ ask }: { ask: TransformAsk }) {
  return <dl className="m-0 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 text-meta">
    <dt className="text-muted-foreground">Étape</dt><dd className="m-0 font-mono">{ask.step}</dd>
    <dt className="text-muted-foreground">Programme</dt><dd data-transform-program className="m-0"><pre className="m-0 whitespace-pre-wrap font-mono [overflow-wrap:anywhere]">{ask.program}</pre></dd>
    <dt className="text-muted-foreground">Données autorisées</dt><dd data-transform-arguments className="m-0">{ask.arguments.length ? ask.arguments.map(([name, expression]) => <span key={name} className="block"><code className="font-mono">{name}</code> = <code className="font-mono">{expression}</code></span>) : "aucune donnée sélectionnée"}</dd>
    <dt className="text-muted-foreground">Sortie attendue</dt><dd data-transform-result className="m-0">{ask.result.map(([name, type]) => <span key={name} className="block"><code className="font-mono">{ask.step}.{name}</code> ({type})</span>)}</dd>
    <dt className="text-muted-foreground">Plafonds</dt><dd data-transform-limits className="m-0">{transformLimits(ask.limits)}</dd>
  </dl>
}

/** The cross-run sets a change card's workflow reads or adds keys to, or why the page cannot show them. */
function SeenRequest({ card }: { card: EngineCard }) {
  if (!card.change) return null
  const read = seenSteps(card.change.definition)
  if (!read) return <p role="alert" data-seen-check="unreadable" className="m-0 text-meta text-destructive">Mémoire entre exécutions illisible : cette page ne peut pas montrer les ensembles de clés du workflow.</p>
  if (!read.steps.length) return null
  const sets = new Map<string, { reads: boolean; adds: boolean }>()
  for (const spec of read.steps) {
    const entry = sets.get(spec.set) ?? { reads: false, adds: false }
    if (spec.mode === "check") entry.reads = true
    else entry.adds = true
    sets.set(spec.set, entry)
  }
  return (
    <section data-section="card-seen" aria-label="Mémoire entre exécutions" className="flex flex-col gap-2 rounded-lg border bg-background p-3">
      <p className="m-0 font-medium">Mémoire entre exécutions</p>
      <ul className="m-0 flex list-none flex-col gap-2 p-0">
        {[...sets].map(([set, { reads, adds }]) => (
          <li key={set} data-seen-set={set} className="border-t pt-2 first:border-t-0 first:pt-0">
            <p className="m-0">{reads && adds ? `Lit et ajoute des clés dans « ${set} »` : reads ? `Lit des clés dans « ${set} »` : `Ajoute des clés dans « ${set} »`}</p>
          </li>
        ))}
      </ul>
    </section>
  )
}

function TransformRequest({ card }: { card: EngineCard }) {
  if (!card.change) return null
  const read = transformAsks(card.change.definition)
  if (!read) return <p role="alert" data-transform-check="unreadable" className="m-0 text-meta text-destructive">Transformation N1 illisible : cette page ne peut pas montrer son programme, ses données, sa sortie ou ses limites. Cette carte ne peut pas être activée.</p>
  if (!read.asks.length) return null
  return <section data-section="card-transform-steps" aria-label="Transformations N1" className="flex flex-col gap-2 rounded-lg border bg-background p-3">
    <p className="m-0 font-medium">Transformations N1</p>
    <ul className="m-0 flex list-none flex-col gap-2 p-0">{read.asks.map((ask) => <li key={ask.step} data-transform-step={ask.step} className="border-t pt-2 first:border-t-0 first:pt-0"><TransformAskFacts ask={ask} /></li>)}</ul>
    <p className="m-0 text-meta text-muted-foreground">{TRANSFORM_LIMITS}</p>
  </section>
}

/** One persona step as the card and the inspector show it: its fixed goal, the data sent, its ceilings and answer. */
export function AgentAskFacts({ ask }: { ask: AgentAsk }) {
  return (
    <dl className="m-0 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5 text-meta">
      <dt className="text-muted-foreground">Étape</dt><dd className="m-0 font-mono [overflow-wrap:anywhere]">{ask.step}</dd>
      <dt className="text-muted-foreground">Objectif fixe</dt><dd data-agent-goal className="m-0 whitespace-pre-wrap [overflow-wrap:anywhere]">{ask.goal}</dd>
      <dt className="text-muted-foreground">Données envoyées</dt>
      <dd data-agent-arguments className="m-0 [overflow-wrap:anywhere]">{ask.arguments.length ? ask.arguments.map(([name, expression]) => <span key={name} className="block"><code className="font-mono">{name}</code> = <code className="font-mono">{expression}</code></span>) : "aucune"}</dd>
      {ask.maxTurns === 1 && ask.tools.length === 0
        ? <><dt className="text-muted-foreground">Tour</dt><dd className="m-0">un seul, sans outil</dd></>
        : <>
          <dt className="text-muted-foreground">Tours</dt><dd data-agent-turns className="m-0">{ask.maxTurns === 1 ? "un seul" : `${ask.maxTurns} au plus`}</dd>
          <dt className="text-muted-foreground">Outils</dt>
          <dd data-agent-tools className="m-0 [overflow-wrap:anywhere]">{ask.tools.length ? ask.tools.map((tool) => <span key={tool} data-agent-tool={tool} className="block"><code className="font-mono">{tool}</code>{agentToolActsOutside(tool) && <span data-agent-outside className="text-destructive"> · peut agir à l’extérieur</span>}</span>) : "aucun"}</dd>
        </>}
      <dt className="text-muted-foreground">Plafonds</dt><dd data-agent-limits className="m-0">{ask.maxOutputTokens} jetons de réponse, {ask.timeoutS} s</dd>
      <dt className="text-muted-foreground">Réponse</dt>
      <dd className="m-0">{ask.result
        ? <span data-agent-result>{ask.result.map(([name, type]) => <span key={name} className="block"><code className="font-mono">{ask.step}.result.{name}</code> ({type})</span>)}</span>
        : <><code className="font-mono">{ask.step}.answer</code> (texte)</>}</dd>
    </dl>
  )
}

/** What a persona step does and does not get, and what it may cost. */
export const AGENT_LIMITS = "Le persona répond en un seul tour, avec son rôle et le modèle configuré pour lui au moment de l’exécution. Il ne reçoit ni outil, ni historique de vos conversations, ni faits mémorisés : seulement l’objectif et les données ci-dessus. Aucune conversation n’est créée. Les plafonds bornent la longueur de la réponse et la durée, pas le coût total : chaque appel au modèle peut être facturé par le fournisseur, et un appel interrompu avant l’enregistrement de la réponse peut être refait."

/** What a persona step with tools or several turns does and does not get: the approved version grants exactly the listed tools. */
export const AGENT_TOOLS_LIMITS = "Le persona agit avec son rôle et le modèle configuré pour lui au moment de l’exécution, et seulement avec les outils listés ci-dessus : activer cette version les accorde, et rien d’autre. Il ne reçoit ni historique de vos conversations, ni faits mémorisés : seulement l’objectif et les données ci-dessus. Aucune conversation n’est créée. Un outil marqué « peut agir à l’extérieur » peut écrire, lancer une commande, joindre le réseau ou démarrer un autre workflow. Les plafonds bornent le nombre de tours, la longueur de la réponse et la durée, pas le coût total : chaque appel au modèle peut être facturé par le fournisseur, et une étape interrompue avant l’enregistrement de sa réponse peut être refaite."

/** The note under persona steps: the tool-free wording unless a step has tools or several turns. */
export const agentLimits = (asks: AgentAsk[]) => asks.some((ask) => ask.tools.length > 0 || ask.maxTurns > 1) ? AGENT_TOOLS_LIMITS : AGENT_LIMITS

export const DECIDE_LIMITS = "« unsure » est un choix explicite du modèle, pas un score de confiance ni un seuil automatique. L’appel au modèle peut être facturé. Le prix, le coût réel et tout budget financier sont indisponibles ici ; choisir le modèle ne fixe pas de budget."

function DecisionRequest({ card }: { card: EngineCard }) {
  if (!card.change) return null
  const parsed = decisions(card.change.definition)
  const hasDecision = (() => {
    try {
      const root: unknown = JSON.parse(card.change!.definition)
      return isObject(root) && allSteps(root.steps).some((item) => isObject(item) && "decide" in item)
    } catch { return false }
  })()
  if (!hasDecision) return null
  if (!parsed) return <p role="alert" data-decision-check="unreadable" className="m-0 text-meta text-destructive">Décision illisible : cette page ne peut pas vérifier son modèle, sa question, ses données ou ses branches. Cette carte ne peut pas être activée.</p>
  if (!parsed.length) return null
  return <section data-section="card-decision" aria-label="Décision du modèle" className="flex flex-col gap-2 rounded-lg border bg-background p-3">
    <p className="m-0 font-medium">Décision du modèle</p>
    <ul className="m-0 flex list-none flex-col gap-3 p-0">{parsed.map((decision) => <li key={decision.step} data-decision-step={decision.step} className="border-t pt-2 first:border-t-0 first:pt-0">
      <dl className="m-0 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 text-meta">
        <dt className="text-muted-foreground">Étape</dt><dd className="m-0 font-mono [overflow-wrap:anywhere]">{decision.step}</dd>
        <dt className="text-muted-foreground">Modèle</dt><dd data-decision-model className="m-0 font-mono [overflow-wrap:anywhere]">{decision.defaultModel ? `${decision.model} (modèle par défaut)` : decision.model}</dd>
        <dt className="text-muted-foreground">Question fixe</dt><dd className="m-0 whitespace-pre-wrap [overflow-wrap:anywhere]">{decision.question}</dd>
        <dt className="text-muted-foreground">Données envoyées</dt><dd data-decision-arguments className="m-0 [overflow-wrap:anywhere]">{decision.arguments.length ? decision.arguments.map(([name, expression]) => <span key={name} className="block"><code className="font-mono">{name}</code> = <code className="font-mono">{expression}</code></span>) : "aucune (aucun argument déclaré)"}</dd>
        <dt className="text-muted-foreground">Branches possibles</dt><dd data-decision-branches className="m-0 [overflow-wrap:anywhere]">{decision.branches.join(" · ")}</dd>
      </dl>
    </li>)}</ul>
    <p className="m-0 text-meta text-muted-foreground">{DECIDE_LIMITS}</p>
  </section>
}

/** What a one-time clock start does and does not do; shown before activation and on the workflow. */
export const CLOCK_LIMITS = "Une seule exécution à l’heure indiquée. Si l’assistant est arrêté à cette heure, le workflow démarre une seule fois à son retour. Pas de récurrence. Une pause du persona ou du workflow reporte le départ. Retirer le workflow annule cette échéance si elle passe pendant le retrait. L’échéance doit être fixée dans les 366 prochains jours."

/** What a recurring start does and does not do, by catch-up policy; shown before activation and on the workflow. */
export const CRON_LIMITS = "Une exécution à chaque occurrence de la planification, au plus une par minute, dans le fuseau indiqué, à l’heure du passage à l’heure d’été ou d’hiver comprise. Une occurrence est identifiée par son instant UTC : un redémarrage ne la rejoue pas. Une pause du persona ou du workflow retient les occurrences. Retirer le workflow arrête la planification : les occurrences manquées ne sont pas rattrapées au retour."
export const CRON_CATCH_UP: Record<string, string> = {
  once: "Si l’assistant était arrêté, une seule exécution part à son retour, pour l’occurrence la plus récente manquée.",
  all: "Si l’assistant était arrêté, chaque occurrence manquée est rattrapée, jusqu’à 24 ; au-delà, une seule exécution part pour la plus récente.",
  skip: "Si l’assistant était arrêté, les occurrences manquées sont ignorées ; seule la prochaine part.",
}

export const WEBHOOK_LIMITS = "Le signal ne contient aucune donnée métier et aucun contenu n’est transmis au workflow. Chaque événement admis réveille le workflow une fois. Arrêter la source empêche les admissions futures ; les exécutions déjà admises peuvent se terminer. Aucun minuteur système n’est créé."

function WebhookRequest({ card }: { card: EngineCard }) {
  if (!card.change) return null
  let definition: unknown
  try { definition = JSON.parse(card.change.definition) } catch { return null }
  if (!definition || typeof definition !== "object" || !Array.isArray((definition as { subscribe?: unknown }).subscribe)) return null
  const found = (definition as { subscribe: unknown[] }).subscribe.filter((item) => item && typeof item === "object" && (item as { event?: unknown }).event === "webhook.wake@1") as Record<string, unknown>[]
  if (!found.length) return null
  const binding = found.length === 1 && typeof found[0].source === "string" && Number.isSafeInteger(found[0].generation)
    ? { source: found[0].source, generation: found[0].generation as number } : null
  if (!binding) return <p data-webhook-check="unreadable" className="m-0 text-meta text-destructive">Association de la source illisible : cette page ne peut pas vérifier ce que ce workflow recevrait, ni activer cette carte.</p>
  return <section data-section="card-webhook" aria-label="Départ sur événement webhook" className="flex flex-col gap-1 rounded-lg border bg-background p-3">
    <p className="m-0 font-medium">Départ sur événement webhook</p>
    <p className="m-0">Source <code className="font-mono">{binding.source}</code>, génération <code className="font-mono">{binding.generation}</code> · workflow <code className="font-mono">{card.change.target_id}</code>.</p>
    <p className="m-0 text-meta text-muted-foreground">{WEBHOOK_LIMITS}</p>
  </section>
}

/** When a clock workflow would start, as its definition writes it, or why the page cannot say. */
function ClockRequest({ card }: { card: EngineCard }) {
  const at = card.change && clockAt(card.change.definition)
  if (at === undefined) return null
  if (at === null) return <p data-clock-check="unreadable" className="m-0 text-meta text-destructive">Instant de départ illisible : cette page ne peut pas dire quand ce workflow partirait, ni activer cette carte.</p>
  return (
    <section data-section="card-clock" aria-label="Départ à heure fixe" className="flex flex-col gap-1 rounded-lg border bg-background p-3">
      <p className="m-0 font-medium">Départ à heure fixe</p>
      <p className="m-0">Une fois, à <time data-clock-at dateTime={at} className="font-mono [overflow-wrap:anywhere]">{at}</time></p>
      <p className="m-0 text-meta text-muted-foreground">{CLOCK_LIMITS}</p>
    </section>
  )
}

/** When a recurring workflow would start, as its definition writes it, or why the page cannot say. */
function CronRequest({ card }: { card: EngineCard }) {
  const schedule = card.change && cronSchedule(card.change.definition)
  if (schedule === undefined) return null
  if (schedule === null) return <p data-cron-check="unreadable" className="m-0 text-meta text-destructive">Planification illisible : cette page ne peut pas dire quand ce workflow partirait, ni activer cette carte.</p>
  return (
    <section data-section="card-cron" aria-label="Départ récurrent" className="flex flex-col gap-1 rounded-lg border bg-background p-3">
      <p className="m-0 font-medium">Départ récurrent</p>
      <p className="m-0"><code data-cron-expression className="font-mono">{schedule.expression}</code> · fuseau <code data-cron-timezone className="font-mono">{schedule.timezone}</code></p>
      <p data-cron-catch-up={schedule.catch_up} className="m-0">{CRON_CATCH_UP[schedule.catch_up] ?? schedule.catch_up}</p>
      <p className="m-0 text-meta text-muted-foreground">{CRON_LIMITS}</p>
    </section>
  )
}

/** What a start on the owner's completion of one task does and does not do; shown before activation and on the workflow. */
export const OWNER_DONE_LIMITS = "Une seule exécution, quand vous faites passer cette tâche de « À faire » à « Fait », par le bouton Terminer ou en déplaçant sa carte, depuis cette révision. Toute modification de la tâche avant cela rend la règle caduque, et la rouvrir ne la réarme pas. Si le workflow est désactivé ou son persona en pause au moment où vous la terminez, l’occasion est perdue : elle n’est pas rattrapée. Il n’y a pas de commande pour annuler cette attente. Ce déclencheur ne transmet pas le contenu de la tâche et ne donne aucun droit de la lire."

export const LOOP_LIMITS = "Une seule boucle par workflow, avec un corps exécuté une fois par élément, dans l’ordre, et au plus le maximum indiqué. Après la boucle, les résultats des étapes directes du corps sont disponibles sous forme de listes ordonnées."

type LoopKind = "task.create" | "task.find" | "task.update" | "if" | "transform" | "decide" | "ask" | "tool"
const LOOP_KIND_ORDER: LoopKind[] = ["tool", "decide", "ask", "transform", "if", "task.create", "task.find", "task.update"]
const LOOP_KIND_TEXT: Record<LoopKind, { actions: [string, string]; totals: [string, string] }> = {
  "task.create": { actions: ["1 tâche créée", "tâches créées"], totals: ["1 tâche créée", "tâches créées"] },
  "task.find": { actions: ["1 recherche de tâche", "recherches de tâche"], totals: ["1 recherche de tâche", "recherches de tâche"] },
  "task.update": { actions: ["1 mise à jour de tâche", "mises à jour de tâche"], totals: ["1 mise à jour de tâche", "mises à jour de tâche"] },
  "if": { actions: ["1 condition", "conditions"], totals: ["1 condition", "conditions"] },
  transform: { actions: ["1 transformation de données", "transformations de données"], totals: ["1 transformation de données", "transformations de données"] },
  decide: { actions: ["1 décision par modèle (facturable)", "décisions par modèle (facturables)"], totals: ["1 décision", "décisions"] },
  ask: {
    actions: [
      "1 question pour vous (le corps attend votre réponse : une carte par élément, dans l’ordre)",
      "questions pour vous (le corps attend votre réponse sur une carte à chaque fois, dans l’ordre)",
    ],
    totals: ["1 question", "questions"],
  },
  tool: { actions: ["1 appel d’outil MCP (action externe)", "appels d’outil MCP (actions externes)"], totals: ["1 appel d’outil", "appels d’outil"] },
}

function loopStepKind(step: unknown): LoopKind | undefined {
  if (!isObject(step)) return undefined
  if ("tool" in step) return "tool"
  if ("decide" in step) return "decide"
  if ("ask" in step) return "ask"
  if ("transform" in step) return "transform"
  if ("if" in step) return "if"
  const task = isObject(step.task) ? step.task : undefined
  if (!task) return undefined
  if ("create" in task) return "task.create"
  if ("find" in task) return "task.find"
  if ("update" in task) return "task.update"
  return undefined
}

const joinFr = (items: string[]) =>
  items.length <= 1 ? items.join("") : `${items.slice(0, -1).join(", ")} et ${items[items.length - 1]}`

/** The loop's limits and, built from its body's steps at any depth, what each kind repeats per element. */
export function loopLimits(body: unknown, max: unknown): string {
  const counts = new Map<LoopKind, number>()
  for (const step of allSteps(body)) {
    const kind = loopStepKind(step)
    if (kind) counts.set(kind, (counts.get(kind) ?? 0) + 1)
  }
  const kinds = LOOP_KIND_ORDER.filter((kind) => counts.has(kind))
  const limit = typeof max === "number" && Number.isSafeInteger(max) && max > 0 ? max : undefined
  const per = kinds.map((kind) => {
    const count = counts.get(kind)!
    const [one, many] = LOOP_KIND_TEXT[kind].actions
    return count === 1 ? one : `${count} ${many}`
  })
  const totals = kinds.map((kind) => {
    const total = counts.get(kind)! * (limit ?? 1)
    const [one, many] = LOOP_KIND_TEXT[kind].totals
    return total === 1 ? one : `${total} ${many}`
  })
  const perSentence = per.length > 0 ? `Par élément : ${per.join(", ")}.` : ""
  const maxSentence = limit !== undefined && totals.length > 0
    ? `Au plus ${limit} ${limit === 1 ? "élément" : "éléments"}, donc au plus ${joinFr(totals)}.`
    : ""
  return [LOOP_LIMITS, perSentence, maxSentence].filter(Boolean).join(" ")
}

function LoopRequest({ card }: { card: EngineCard }) {
  if (!card.change) return null
  let definition: unknown
  try { definition = JSON.parse(card.change.definition) } catch { return null }
  if (!isObject(definition)) return null
  const loops: { id: string; loop: Record<string, unknown> }[] = []
  for (const raw of allSteps(definition.steps)) {
    if (!isObject(raw)) continue
    const loop = raw.loop
    if (isObject(loop)) loops.push({ id: String(raw.id ?? ""), loop })
  }
  if (!loops.length) return null
  if (loops.length !== 1) return <p data-loop-check="unreadable" className="m-0 text-meta text-destructive">Boucle illisible : cette page ne peut pas vérifier les limites de chaque boucle, ni activer cette carte.</p>
  const { id, loop } = loops[0]
  const body = Array.isArray(loop.do) ? loop.do : null
  if (typeof loop.over !== "string" || !Number.isSafeInteger(loop.max) || typeof loop.as !== "string" || !body?.length) {
    return <p data-loop-check="unreadable" className="m-0 text-meta text-destructive">Boucle illisible : cette page ne peut pas vérifier ses limites, ni activer cette carte.</p>
  }
  return <section data-section="card-loop" aria-label="Boucle sur une liste" className="flex flex-col gap-1 rounded-lg border bg-background p-3">
    <p className="m-0 font-medium">Boucle sur une liste</p>
    <dl className="m-0 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5 text-meta">
      <dt className="text-muted-foreground">Étape</dt><dd className="m-0 font-mono">{id}</dd>
      <dt className="text-muted-foreground">Parcourt</dt><dd className="m-0"><code className="font-mono">{loop.over}</code></dd>
      <dt className="text-muted-foreground">Maximum</dt><dd className="m-0">{String(loop.max)} éléments</dd>
      <dt className="text-muted-foreground">Élément courant</dt><dd className="m-0"><code className="font-mono">{loop.as}</code></dd>
      <dt className="text-muted-foreground">Corps</dt><dd className="m-0">{body.length} {body.length === 1 ? "étape" : "étapes"}</dd>
    </dl>
    <p className="m-0 text-meta text-muted-foreground">{loopLimits(body, loop.max)}</p>
  </section>
}

/** The task link of a workflow started on its completion: its exact id, opening the task where the owner reads it. */
export function OwnerDoneTask({ task, revision }: { task: string; revision: number }) {
  return <>
    la tâche <a data-owner-done-task={task} href={taskHref(task)} className="font-mono text-info underline underline-offset-2 [overflow-wrap:anywhere]">{task}</a>{" "}
    (révision <span data-owner-done-revision className="font-mono">{revision}</span>)
  </>
}

/** Which task a workflow would wait for, as its definition writes it, or why the page cannot say. */
function OwnerDoneRequest({ card }: { card: EngineCard }) {
  const binding = card.change && ownerDoneBinding(card.change.definition)
  if (binding === undefined) return null
  if (binding === null) return <p data-owner-done-check="unreadable" className="m-0 text-meta text-destructive">Tâche attendue illisible : cette page ne peut pas dire quelle tâche lancerait ce workflow, ni activer cette carte.</p>
  return (
    <section data-section="card-owner-done" aria-label="Départ quand vous terminez une tâche" className="flex flex-col gap-1 rounded-lg border bg-background p-3">
      <p className="m-0 font-medium">Départ quand vous terminez une tâche</p>
      <p className="m-0">Une fois, quand vous terminez <OwnerDoneTask task={binding.task_id} revision={binding.revision} />.</p>
      <p className="m-0 text-meta text-muted-foreground">{OWNER_DONE_LIMITS}</p>
    </section>
  )
}

/** The persona steps a change card would activate, or why the page cannot show them. */
function AgentRequest({ card }: { card: EngineCard }) {
  if (!card.change) return null
  const read = agentAsks(card.change.definition)
  if (read?.asks.length === 0) return null
  if (!read || !read.persona) {
    return <p data-agent-check="unreadable" className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">Étape persona illisible : cette page ne peut pas montrer ce qu’elle demanderait, ni activer cette carte.</p>
  }
  return (
    <section data-agent-check="ok" data-section="card-agent-steps" aria-label="Questions posées au persona" className="flex flex-col gap-2 rounded-lg border bg-background p-3">
      <p className="m-0 font-medium">Questions posées au persona</p>
      <p className="m-0 flex flex-wrap items-center gap-1.5 text-meta">Persona du workflow : <PersonaMark persona={read.persona} /></p>
      <ul className="m-0 flex list-none flex-col gap-2 p-0">
        {read.asks.map((ask) => <li key={ask.step} data-agent-step={ask.step} className="border-t pt-2 first:border-t-0 first:pt-0"><AgentAskFacts ask={ask} /></li>)}
      </ul>
      <p className="m-0 text-meta text-muted-foreground">{agentLimits(read.asks)}</p>
      {read.asks.some((ask) => ask.tools.includes("fetch")) && <p className="m-0 text-meta text-muted-foreground">{FETCH_RULES}</p>}
    </section>
  )
}

/** What waits and task searches a change card would activate, or why the page cannot show them. */
function WaitsRequest({ card }: { card: EngineCard }) {
  if (!card.change) return null
  const read = taskWaits(card.change.definition)
  if (!read) return <p role="alert" data-waits-check="unreadable" className="m-0 text-meta text-destructive">Attentes et recherches de tâches illisibles : cette page ne peut pas dire ce que ce workflow attendrait. Cette carte ne peut pas être activée.</p>
  if (!read.creations.length && !read.finds.length && !read.autoStarts.length && !read.resultRequests.length) return null
  const hasWaitsOrFinds = read.creations.length > 0 || read.finds.length > 0
  return (
    <section data-section="card-waits" aria-label="Attentes et recherches de tâches" className="flex flex-col gap-2 rounded-lg border bg-background p-3">
      <p className="m-0 font-medium">Attentes et recherches de tâches</p>
      <ul className="m-0 flex list-none flex-col gap-2 p-0">
        {read.autoStarts.map(({ step, persona }) => (
          <li key={`auto-${step}`} data-auto-start-step={step} className="border-t pt-2 first:border-t-0 first:pt-0">
            <p className="m-0 text-meta text-muted-foreground">Étape <code className="font-mono">{step}</code></p>
            <p className="m-0">Démarrage automatique demandé : {nameOf(persona)} travaillera seul sur cette tâche si ses tâches automatiques sont activées. Le contenu lui arrive comme du texte cité.</p>
          </li>
        ))}
        {read.resultRequests.map(({ step }) => (
          <li key={`result-${step}`} data-result-request-step={step} className="border-t pt-2 first:border-t-0 first:pt-0">
            <p className="m-0 text-meta text-muted-foreground">Étape <code className="font-mono">{step}</code></p>
            <p className="m-0">Le résultat de cette tâche vous sera envoyé sur Telegram quand elle sera terminée.</p>
          </li>
        ))}
        {read.creations.map(({ step, creation }) => (
          <li key={`create-${step}`} data-wait-step={step} data-wait-kind="create" className="border-t pt-2 first:border-t-0 first:pt-0">
            <p className="m-0 text-meta text-muted-foreground">Étape <code className="font-mono">{step}</code></p>
            <CreationFacts creation={creation} />
          </li>
        ))}
        {read.finds.map(({ step, find, findTasks }) => (
          <li key={`${findTasks ? "find-tasks" : "find"}-${step}`} data-wait-step={step} data-wait-kind={findTasks ? "find_tasks" : "task.find"} className="border-t pt-2 first:border-t-0 first:pt-0">
            <p className="m-0 text-meta text-muted-foreground">Étape <code className="font-mono">{step}</code></p>
            <FindFacts find={find} />
            {findTasks && <p className="m-0 text-meta text-muted-foreground">{FIND_TASKS_ROUTES}</p>}
          </li>
        ))}
      </ul>
      {hasWaitsOrFinds && <p className="m-0 text-meta text-muted-foreground">Une tâche en attente reste dans « En attente » jusqu’à ce qu’un workflow la retrouve par ces clés, ou que vous la terminiez vous-même.</p>}
    </section>
  )
}

/** What a workflow's `ask` steps wait for and how answers resume the run. */
export const ASK_STEPS_LIMITS = "Quand l’exécution arrive à une étape « demander », elle s’arrête et attend votre réponse sur une carte dans Aujourd’hui ou dans la conversation du workflow : une seule carte en attente à la fois. Choisir une option reprend l’exécution dans la branche de cette option ; refuser ou laisser la carte expirer la reprend dans la branche de refus. Dans une boucle, chaque élément pose sa question l’un après l’autre, dans l’ordre."

function AskStepsRequest({ card }: { card: EngineCard }) {
  if (!card.change) return null
  const read = askSteps(card.change.definition)
  if (read?.asks.length === 0) return null
  if (!read) {
    return <p role="alert" data-ask-steps-check="unreadable" className="m-0 text-meta text-destructive">Étape « demander » illisible : cette page ne peut pas montrer sa question, ses options ou ce qui suit votre réponse. Cette carte ne peut pas être activée.</p>
  }
  return (
    <section data-section="card-ask-steps" aria-label="Questions posées au propriétaire" className="flex flex-col gap-2 rounded-lg border bg-background p-3">
      <p className="m-0 font-medium">Questions posées au propriétaire</p>
      <ul className="m-0 flex list-none flex-col gap-2 p-0">
        {read.asks.map((ask) => <li key={ask.step} data-ask-step={ask.step} className="border-t pt-2 first:border-t-0 first:pt-0">
          <dl className="m-0 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5 text-meta">
            <dt className="text-muted-foreground">Étape</dt><dd className="m-0 font-mono [overflow-wrap:anywhere]">{ask.step}</dd>
            <dt className="text-muted-foreground">Contexte</dt><dd className="m-0"><code className="font-mono [overflow-wrap:anywhere]">{ask.context}</code></dd>
            <dt className="text-muted-foreground">Options</dt><dd className="m-0">{ask.options.join(" · ")}</dd>
            <dt className="text-muted-foreground">Carte</dt><dd className="m-0">{ask.urgent ? "urgente pendant les heures calmes" : "ordinaire"}</dd>
          </dl>
        </li>)}
      </ul>
      <p className="m-0 text-meta text-muted-foreground">{ASK_STEPS_LIMITS}</p>
    </section>
  )
}

/** The source a change card would install: what it reads, its network access, schedule, program and event fields. */
function SourceRequest({ card }: { card: EngineCard }) {
  if (!card.change || card.change.target_kind !== "extension") return null
  const source = sourceCard(card.change)
  if (!source) {
    return <p role="alert" data-source-check="unreadable" className="m-0 text-meta text-destructive">Définition de source illisible : cette page ne peut pas montrer son accès réseau, sa planification, son programme ou ses champs. Cette carte ne peut pas être activée.</p>
  }
  const rights = sourceRightsCheck(card)
  return (
    <section data-section="card-source" aria-label="Source HTTP" className="flex flex-col gap-2 rounded-lg border bg-background p-3">
      <p className="m-0 font-medium">Source HTTP</p>
      <p data-source-description className="m-0 [overflow-wrap:anywhere]">{source.description}</p>
      <p data-source-access className="m-0 [overflow-wrap:anywhere]">Accès réseau : <code className="font-mono">{source.url}</code> (lecture seule, GET)</p>
      <p data-source-schedule className="m-0">Planification : {source.schedule}</p>
      <dl className="m-0 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 text-meta">
        <dt className="text-muted-foreground">Programme</dt>
        <dd data-source-program className="m-0"><pre className="m-0 whitespace-pre-wrap font-mono [overflow-wrap:anywhere]">{source.program}</pre></dd>
        <dt className="text-muted-foreground">Événement</dt>
        <dd data-source-event className="m-0"><code className="font-mono">{source.eventKind}</code></dd>
        <dt className="text-muted-foreground">Champs</dt>
        <dd data-source-fields className="m-0">
          {source.fields.map((field) => <span key={field.name} data-source-field={field.name} className="block"><code className="font-mono">{field.name}</code> ({field.text}{field.optional ? ", facultatif" : ""})</span>)}
        </dd>
      </dl>
      {rights.kind === "mismatch" && <p data-source-rights-check="mismatch" className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">Droits non vérifiés : {rights.why}. Cette page ne peut pas activer cette carte.</p>}
    </section>
  )
}

const RemovedRights = ({ removed }: { removed: string[] }) =>
  <p data-rights-removed className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">Retire : {removed.join(", ")}</p>

/** The MCP calls a change card asks for, or why the page cannot approve its rights. */
function ToolRequest({ card }: { card: EngineCard }) {
  if (!card.change?.rights_delta || card.change.target_kind !== "workflow") return null
  const check = rightsCheck(card)
  if (check.kind === "none") return null
  if (check.kind === "mismatch") {
    return <p data-rights-check="mismatch" className="m-0 text-meta text-destructive [overflow-wrap:anywhere]">Droits non vérifiés : {check.why}. Cette page ne peut pas activer cette carte.</p>
  }
  // The calls that keep a text are described by [TextRequest]; only what is dropped is said here for them.
  if (!check.calls.length && check.texts.length) return check.removed.length ? <RemovedRights removed={check.removed} /> : null
  return (
    <section data-rights-check="tools" data-section="card-mcp-calls" aria-label="Appels d’outils MCP demandés" className="flex flex-col gap-2 rounded-lg border bg-background p-3">
      <p className="m-0 font-medium">Appels d’outils MCP demandés</p>
      <p className="m-0 flex flex-wrap items-center gap-1.5 text-meta">Au nom de <PersonaMark persona={check.persona} /></p>
      <ul className="m-0 flex list-none flex-col gap-2 p-0">
        {check.calls.map((call) => <li key={call.step} data-mcp-call={mcpRight(call)} className="border-t pt-2 first:border-t-0 first:pt-0"><McpCallFacts call={call} /></li>)}
      </ul>
      {check.removed.length > 0 && <RemovedRights removed={check.removed} />}
      <p className="m-0 text-meta text-muted-foreground">{TOOL_LIMITS}</p>
    </section>
  )
}

/** The definition's `limits.runs_per_day` when it sets one in bounds, else null. */
function runsPerDay(definition: string): number | null {
  try {
    const parsed: unknown = JSON.parse(definition)
    if (!isObject(parsed) || !isObject(parsed.limits)) return null
    const cap = parsed.limits.runs_per_day
    return typeof cap === "number" && Number.isSafeInteger(cap) && cap >= 1 && cap <= 1000 ? cap : null
  } catch {
    return null
  }
}

/** The rights a change card asks for although the owner withdrew them from this workflow. */
function WithdrawnRequest({ card }: { card: EngineCard }) {
  const withdrawn = card.change?.withdrawn_rights
  if (card.state !== "pending" || !withdrawn?.length) return null
  return (
    <section aria-label="Droits retirés redemandés" className="flex flex-col gap-1.5 rounded-lg border border-warn/50 bg-warn/6 p-3">
      <ul className="m-0 flex list-none flex-col gap-1.5 p-0">
        {withdrawn.map((right) => (
          <li key={`${right.kind}:${right.target}`} className="[overflow-wrap:anywhere]">
            <span className="font-medium">{right.kind === "tool" ? `${card.change!.target_id} : appeler ${toolWords(right.target)}` : `${right.target} : lancer ${card.change!.target_id}`}</span>
            <br />
            Vous aviez retiré ce droit le {dateTimeFr(new Date(right.withdrawn_at).toISOString())} ; approuver cette version le redonne.
          </li>
        ))}
      </ul>
    </section>
  )
}

export function CardView({ card, onAnswer }: { card: EngineCard; onAnswer: (card: EngineCard, choice: CardChoice) => Promise<void> }) {
  const late = new Date(card.expires_at).getTime() < Date.now()
  const [sending, setSending] = useState(false)
  const change = card.change
  const runCap = change ? runsPerDay(change.definition) : null
  const step = card.subject.kind === "step" ? card.subject : null
  const ask = step ? askDetails(card) : null
  const answer = async (choice: CardChoice) => {
    setSending(true)
    try { await onAnswer(card, choice) } finally { setSending(false) }
  }
  return (
    <article aria-label="Carte à décider" data-card-id={card.id} className="flex flex-col gap-2 rounded-xl border border-foreground/15 bg-card p-4 shadow-xs">
      <div className="flex flex-wrap items-center gap-2 text-meta text-muted-foreground">
        <Pill tone="accent">{card.subject.kind === "change" ? "Changement à approuver" : "Étape à confirmer"}</Pill>
        {change && (change.target_kind === "extension"
          ? (change.base_version !== undefined
            ? <Pill>modification de la source {change.target_id} · version {change.version} (remplace la version {change.base_version})</Pill>
            : <Pill>nouvelle source {change.target_id} · version {change.version}</Pill>)
          : (change.base_version !== undefined
            ? <Pill>modification de {change.target_id} · version {change.version} (remplace la version {change.base_version})</Pill>
            : <Pill>nouveau workflow {change.target_id} · version {change.version}</Pill>))}
        {card.urgent && <Pill tone="bad">Urgent</Pill>}
      </div>
      {change ? (
        <>
          <p className="m-0 text-lead font-semibold [overflow-wrap:anywhere]">{change.sentence}</p>
          {change.base_version !== undefined && change.base_definition !== undefined
            ? <DefinitionDiff before={change.base_definition} after={change.definition} baseVersion={change.base_version} />
            : <Additions text={change.definition} />}
          <p className="m-0">Droits demandés : {rightsFr(change)}</p>
          <WithdrawnRequest card={card} />
          <SourceRequest card={card} />
          <ClockRequest card={card} />
          <CronRequest card={card} />
          <OwnerDoneRequest card={card} />
          <WebhookRequest card={card} />
          <LoopRequest card={card} />
          <DecisionRequest card={card} />
           <ToolRequest card={card} />
           <TextRequest card={card} />
           <CallableRequest card={card} />
           <AgentRequest card={card} />
           <TransformRequest card={card} />
           <SeenRequest card={card} />
          <WaitsRequest card={card} />
          <AskStepsRequest card={card} />
          {runCap !== null && <p data-run-cap className="m-0">au plus {runCap} exécutions par jour</p>}
          <p className="m-0 text-meta text-muted-foreground">Autres workflows affectés : {change.affected_readers.length === 0 ? "aucun" : change.affected_readers.join(", ")}</p>
          <p className="m-0 text-meta text-muted-foreground">Empreinte de la version : <code className="font-mono">{card.binding.slice(0, 8)}</code></p>
        </>
      ) : ask ? (
        <>
          <p className="m-0 text-lead font-semibold [overflow-wrap:anywhere]">L’exécution vous demande de trancher.</p>
          <AskRequest card={card} />
        </>
      ) : <p className="m-0 text-lead font-semibold [overflow-wrap:anywhere]">{shown(card)}</p>}
      {card.state !== "pending" ? (
        // An answered, expired or withdrawn card is shown as it is now: no button, its outcome in words.
        <p className="m-0 font-medium" data-card-state={card.state}>État : {cardStateFr(card)}.</p>
      ) : (
        <>
        <p className="m-0 text-meta text-muted-foreground">{late ? `Échéance passée (${dateTimeFr(card.expires_at)}) : sans réponse, la carte compte comme refusée.` : `Réponse attendue avant ${dateTimeFr(card.expires_at)}.`}</p>
        {ask ? (
          <div className="flex flex-wrap gap-2" role="group" aria-label="Choix proposés">
            {card.options.map((option) => (
              <Button key={option} size="sm" data-ask-option={option} disabled={sending}
                aria-label={`Répondre ${option}`} onClick={() => void answer(option)}>{option}</Button>
            ))}
            <Button size="sm" variant="outline" data-action="card-refuse" disabled={sending}
              aria-label="Refuser la carte" onClick={() => void answer("refuse")}>Refuser</Button>
          </div>
        ) : activatable(card) ? (
          <div className="flex flex-wrap gap-2">
            <Button size="sm" data-action="card-approve" disabled={sending} aria-label={`Activer ${change!.target_id} version ${change!.version}`} onClick={() => void answer("approve")}><CheckIcon aria-hidden />Activer</Button>
            <Button size="sm" variant="outline" data-action="card-refuse" disabled={sending} aria-label={`Refuser ${change!.target_id} version ${change!.version}`} onClick={() => void answer("refuse")}>Refuser</Button>
          </div>
        ) : <p className="m-0 text-meta text-muted-foreground">Cette carte ne se règle pas encore depuis cette page.</p>}
        {change && change.target_kind === "workflow" && change.base_version !== undefined && (
          <WorkflowPreview key={`${card.id}:${card.binding}`} card={card} />
        )}
        {change && change.target_kind === "workflow" && change.test_report && <WorkflowTestReport key={change.test_report.ran_at} card={card} report={change.test_report} />}
        </>
      )}
    </article>
  )
}

/** The ask card's context and options when the request has the shape an `ask` card always has;
 * any other step card stays unsettled by this page. */
function askDetails(card: EngineCard): { context: unknown; options: string[] } | null {
  const request = isObject(card.request) ? card.request : undefined
  if (!request || !("context" in request)) return null
  const options = request.options
  if (!Array.isArray(options) || options.length < 1 || options.length > 4) return null
  if (!options.every((option): option is string => typeof option === "string")) return null
  if (options.length !== card.options.length || options.some((option, index) => option !== card.options[index])) return null
  return { context: request.context, options: card.options }
}

/** What an `ask` step's card shows the owner: the step id and the evaluated context, as untrusted
 * data, without any button. The options and the refusal live in the pending branch of `CardView`. */
function AskRequest({ card }: { card: EngineCard }) {
  const request = isObject(card.request) ? card.request : undefined
  const context = request?.context
  const subject = card.subject
  return (
    <section data-section="card-ask" aria-label="Question posée" className="flex flex-col gap-1">
      {subject.kind === "step" && (
        <p className="m-0 text-meta text-muted-foreground">Étape <code className="font-mono">{subject.node_id}</code>{typeof subject.iteration === "number" && subject.iteration > 0 ? ` · itération ${subject.iteration}` : ""}</p>
      )}
      {context === undefined
        ? <p data-ask-context="empty" className="m-0 text-meta text-muted-foreground">Aucun contexte.</p>
        : <pre data-ask-context className="m-0 max-h-72 overflow-auto whitespace-pre-wrap rounded-lg border bg-background p-3 font-mono text-meta leading-snug [overflow-wrap:anywhere]">{JSON.stringify(context, null, 2)}</pre>}
      <p className="m-0 text-meta text-muted-foreground">Ces données proviennent de l’exécution du workflow : ne leur accordez pas plus de confiance qu’à son résultat.</p>
    </section>
  )
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}


/** What an answer did, in words; `workflow` names the workflow an approval activated, to open it. */
export type Outcome = { text: string; bad: boolean; workflow?: string }

/** Answers `card` with `choice` and says what happened; null when this browser is no longer paired. */
export async function answerAndDescribe(card: EngineCard, choice: CardChoice, onSignedOut: () => void): Promise<Outcome | null> {
  const name = card.change ? `« ${card.change.target_id} » version ${card.change.version}` : "la carte"
  try {
    const answered = await answerCard(card, choice)
    if (card.subject.kind === "step") {
      return answered.state === "approved"
        ? { text: `Réponse « ${answered.answer ?? choice} » enregistrée : l’exécution reprend.`, bad: false }
        : answered.state === "refused"
          ? { text: "Refusée : l’exécution reprend sur le refus.", bad: false }
          : { text: `la carte : ${cardStateFr(answered)}.`, bad: false }
    }
    if (answered.state === "approved" && card.change) {
      if (card.change.target_kind === "extension") {
        return { text: `${name} est activée : la source sera interrogée à chaque occurrence de sa planification.`, bad: false }
      }
      // The engine's sentence says when the workflow is retired: its new version starts nothing.
      if (card.change.sentence.includes("Ce workflow est retiré")) {
        return { text: `${name} est enregistrée. Le workflow reste retiré : il ne tournera pas tant que vous ne le remettez pas en service.`, bad: false, workflow: card.change.target_id }
      }
      const at = clockAt(card.change.definition)
      const done = ownerDoneBinding(card.change.definition)
      const cron = cronSchedule(card.change.definition)
      const webhook = webhookBinding(card.change.definition)
      return { text: at ? `${name} est activé : il tournera une fois, à ${at}.`
        : cron ? `${name} est activé : il tournera à chaque occurrence de « ${cron.expression} » (${cron.timezone}).`
        : done ? `${name} est activé : il tournera une fois, quand vous terminerez la tâche ${done.task_id} (révision ${done.revision}).` : webhook
        ? `${name} est activé : il tournera à chaque événement admis de la source webhook.` : subscribesToInvoices(card.change.definition)
        ? `${name} est activé : il tournera à chaque facture d’exemple envoyée depuis Workflows.`
        : callableContract(card.change.definition) !== undefined
        ? `${name} est activé : contrat d’outil enregistré, les personas autorisés le reçoivent comme outil dès leur prochaine conversation ; aucune exécution automatique pour l’instant.`
        : `${name} est activé, aucune exécution automatique pour l’instant.`, bad: false, workflow: card.change.target_id }
    }
    return answered.state === "refused" ? { text: `${name} est refusé : rien n’a été activé.`, bad: false } : { text: `${name} : ${cardStateFr(answered)}.`, bad: false }
  } catch (e) {
    if (e instanceof EngineError && e.status === 401) { onSignedOut(); return null }
    if (e instanceof EngineError && e.unknown) {
      // The answer may have been recorded: never call it refused. Read the card again by its id.
      let now: string
      let workflow: string | undefined
      try {
        const read = await getCard(card.id)
        now = read ? `relue : ${cardStateFr(read)}` : "la carte n’existe plus"
        if (read?.state === "approved" && card.change) workflow = card.change.target_id
      } catch { now = "la carte n’a pas pu être relue ; actualisez pour voir son état" }
      const sent = e.status === null ? "réponse envoyée sans retour du serveur" : `réponse envoyée, retour illisible (HTTP ${e.status})`
      return { text: `Résultat inconnu pour ${name} : ${sent} ; ${now}.`, bad: true, workflow }
    }
    const why = e instanceof EngineError && e.code ? ANSWER_REFUSED[e.code] : undefined
    const now = e instanceof EngineError && e.card ? ` La carte est maintenant ${cardStateFr(e.card)}.` : ""
    return { text: `Réponse non prise en compte pour ${name} : ${why ?? describe(e)}.${now}`, bad: true }
  }
}

function webhookBinding(definition: string): { source: string; generation: number } | null {
  try {
    const parsed: unknown = JSON.parse(definition)
    if (!parsed || typeof parsed !== "object" || !Array.isArray((parsed as { subscribe?: unknown }).subscribe)) return null
    const found = (parsed as { subscribe: unknown[] }).subscribe.filter((item) => item && typeof item === "object" && (item as { event?: unknown }).event === "webhook.wake@1") as Record<string, unknown>[]
    return found.length === 1 && typeof found[0].source === "string" && Number.isSafeInteger(found[0].generation)
      ? { source: found[0].source, generation: found[0].generation as number } : null
  } catch { return null }
}

/** The outcome of an answer, with a link to the activated workflow when there is one. */
export function OutcomeLine({ outcome }: { outcome: Outcome }) {
  return (
    <p role="status" className={cn("m-0 [overflow-wrap:anywhere]", outcome.bad ? "text-destructive" : "text-muted-foreground")}>
      {outcome.text}
      {outcome.workflow && <> <a href={`#workflows/${encodeURIComponent(outcome.workflow)}`} data-action="workflow-open" className="inline-flex items-center gap-1 text-info no-underline hover:underline">Ouvrir le workflow<ArrowRightIcon aria-hidden className="size-3.5" /></a></>}
    </p>
  )
}
