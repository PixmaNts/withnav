import type { ReactNode } from "react"
import { BookOpenIcon, CalculatorIcon, CheckSquareIcon, GaugeIcon, HandPointingIcon, HourglassIcon, LightningIcon, PlugIcon, ProhibitIcon, RepeatIcon, RobotIcon, SparkleIcon, TextAlignLeftIcon, type Icon } from "@phosphor-icons/react"
import { extensionOf, agentAsks, agentToolActsOutside, agentToolWords, allSteps, callableContract, decisions, sourceCard, taskWaits, type AgentAsk, type CardChange } from "./api"
import { typo, words } from "../display/values"
import { loopTotals } from "./loop-words"
import { nameOf } from "./persona-names"
import { objectValue, type ObjectValue } from "./workflow-graph"

/**
 * What approving a version lets it do, in short sentences Bosco derives from the definition: never from what its
 * author says of it. The exact facts stand folded under them, and what cannot be read is said by the card.
 */
type Ability = { icon: Icon; text: ReactNode; key: string }

const list = (names: string[], last = "et") => names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} ${last} ${names[names.length - 1]}`
const B = ({ children }: { children: ReactNode }) => <strong className="font-semibold">{children}</strong>

/** A value a definition always writes the same, as it reads; else the expression that gives it, as it is written. */
const written = (expression: unknown) => /^'([^'\\]*)'$/.exec(String(expression))?.[1] ?? String(expression)

const count = (n: number, one: string, many = `${one}s`) => `${n} ${n > 1 ? many : one}`

/** How long a `schedule` step holds the run. */
function wait(schedule: ObjectValue): string {
  const total = schedule.in_minutes
  if (typeof total === "number") {
    const parts = [[Math.floor(total / 1440), "jour"], [Math.floor(total % 1440 / 60), "heure"], [total % 60, "minute"]] as const
    return `Attend ${list(parts.filter(([n]) => n > 0).map(([n, unit]) => count(n, unit)))} avant de continuer.`
  }
  const at = /^'([^'\\]*)'$/.exec(String(schedule.at))?.[1]
  const day = at && words(at)
  return `Attend ${day && day !== at ? `jusqu’au ${day}` : "jusqu’à une date connue à ce moment-là"} avant de continuer.`
}

const ceilings = (ask: AgentAsk) =>
  `${ask.maxTurns === 1 ? "un seul tour" : `${ask.maxTurns} tours au plus`}, ${count(ask.maxOutputTokens, "jeton")} de réponse, ${ask.timeoutS} s${ask.result ? ", réponse redemandée deux fois au plus" : ""}`

function abilities(change: CardChange): Ability[] {
  if (change.target_kind === "source") {
    const source = sourceCard(change)
    return source ? [
      { key: "read", icon: BookOpenIcon, text: <>Lit <B>{source.url}</B>, sans rien y envoyer.</> },
      { key: "program", icon: CalculatorIcon, text: "Trie la réponse avec un petit programme, sans fichier ni réseau." },
      { key: "event", icon: LightningIcon, text: <>Prévient les workflows qui attendent <B>{source.eventKind}</B>.</> },
    ] : []
  }
  let root: ObjectValue | undefined
  try { root = objectValue(JSON.parse(change.definition)) } catch { return [] }
  if (!root) return []
  const persona = nameOf(typeof root.persona === "string" ? root.persona : "")
  const steps = allSteps(root.steps).map(objectValue).filter((step) => step !== undefined)
  const asks = new Map((agentAsks(change.definition)?.asks ?? []).map((ask) => [ask.step, ask]))
  const models = new Map((decisions(change.definition) ?? []).map((decision) => [decision.step, decision]))
  const waits = taskWaits(change.definition)
  const several = steps.some((step) => "loop" in step)
  const often = (has: (step: ObjectValue) => boolean) => (several ? 2 : steps.filter(has).length)
  const found = new Map<string, Ability>()
  const add = (key: string, icon: Icon, text: ReactNode) => { if (!found.has(key)) found.set(key, { key, icon, text }) }
  for (const step of steps) {
    const id = String(step.id ?? "")
    const tool = objectValue(step.tool), task = objectValue(step.task), ask = objectValue(step.ask), seen = objectValue(step.seen)
    if (tool && typeof tool.native === "string") {
      if (tool.native === "fetch") add("fetch", BookOpenIcon, "Lit des pages web, aux seules adresses qu’une règle écrite autorise.")
      else add("files", BookOpenIcon, `Lit des fichiers du dossier de travail de ${persona}.`)
    } else if (tool && extensionOf(String(tool.server))) {
      const writes = tool.access === "write"
      add(`mcp:${tool.server}/${tool.name}`, PlugIcon, <>{writes ? "Écrit dans" : "Lit dans"} l’extension <B>{extensionOf(String(tool.server))}</B> (action <B>{String(tool.name)}</B>).</>)
    } else if (tool) add(`mcp:${tool.server}/${tool.name}`, PlugIcon, <>Appelle l’outil <B>{String(tool.name)}</B> du serveur <B>{String(tool.server)}</B>, au nom de {persona}, si une règle écrite l’autorise.</>)
    const agent = asks.get(id)
    if (agent) {
      const outside = agent.tools.filter((tool) => agentToolActsOutside(tool) && !change.reading_tools?.includes(tool))
      if (agent.tools.length) add(`agent:${id}`, RobotIcon, <>Fait travailler {persona} avec {agent.tools.length > 1 ? "les outils" : "l’outil"} {agent.tools.map(agentToolWords).join(", ")}{typo(" : ")}{ceilings(agent)}.{outside.length > 0 && <span className="text-destructive"> Avec {list(outside.map(agentToolWords))}, il peut agir à l’extérieur.</span>}</>)
      else add(`agent:${id}`, RobotIcon, `Demande une réponse à ${persona}, sans lui donner d’outil : ${ceilings(agent)}.`)
    }
    const decision = models.get(id)
    if (decision) add(`decide:${decision.model}`, SparkleIcon, `Pose une question à un modèle (${decision.model}).`)
    if ("transform" in step) add("transform", CalculatorIcon, "Fait un calcul, sans fichier ni réseau.")
    const choose = objectValue(ask?.choose)
    if (choose) add(`ask:${id}`, HandPointingIcon, `S’arrête pour vous faire choisir un élément, ou aucun, dans « ${String(choose.from).split(".").pop()} » (20 au plus). « Aucun », une carte expirée ou une liste vide suivent le chemin « aucun »${Array.isArray(ask!.on_refused) && ask!.on_refused.length ? "" : ", qui ne fait rien"}.${ask!.urgent === true ? " Une question urgente n’attend pas la fin des heures calmes." : ""}`)
    if (ask && Array.isArray(ask.options)) add(`ask:${id}`, HandPointingIcon, `S’arrête pour vous demander de choisir : ${list(ask.options.map(String), "ou")}. Refuser ou laisser la carte expirer suit le chemin du refus${Array.isArray(ask.on_refused) && ask.on_refused.length ? "" : ", qui ne fait rien"}.${ask.urgent === true ? " Une question urgente n’attend pas la fin des heures calmes." : ""}`)
    const create = objectValue(task?.create)
    if (create) {
      const to = typeof create.assignee === "string" && create.assignee.startsWith("persona:") ? nameOf(create.assignee.slice(8)) : "vous"
      const keys = Object.entries(objectValue(create.waiting_for) ?? {}).map(([key, expression]) => `${key} : ${written(expression)}`)
      if (keys.length) add(`wait:${id}`, HourglassIcon, `Crée une tâche « En attente » pour ${to}, reconnue par ${keys.join(", ")}. Elle attend qu’un workflow la retrouve, ou que ${to === "vous" ? "vous la terminiez" : "quelqu’un la termine"}.`)
      const one = often((other) => objectValue(objectValue(other.task)?.create)?.assignee === create.assignee) < 2
      if (!keys.length) add(`create:${to}`, CheckSquareIcon, `Crée ${one ? "une tâche" : "des tâches"} pour ${to}.`)
    }
    if (task && "update" in task) add("update", CheckSquareIcon, "Fait avancer une tâche existante.")
    if ((task && "find" in task) || "find_tasks" in step) add("find", BookOpenIcon, "Cherche parmi vos tâches.")
    if (seen) add(`seen:${seen.set}`, RepeatIcon, `Se souvient de ce qu’il a déjà vu (${String(seen.set)}).`)
    const schedule = objectValue(step.schedule), loop = objectValue(step.loop)
    if (schedule) add(`schedule:${id}`, HourglassIcon, wait(schedule))
    if (loop) add(`loop:${id}`, RepeatIcon, `Recommence pour chaque élément : ${loopTotals(loop.do, loop.max).replace(/^Au/, "au") || "sans maximum lisible."}`)
    const call = objectValue(step.call)
    if (call) add(`call:${call.workflow}`, LightningIcon, <>Lance le workflow <B>{String(call.workflow)}</B>.</>)
  }
  for (const { persona: alone } of waits?.autoStarts ?? []) add(`auto:${alone}`, RobotIcon, `${nameOf(alone)} commencera sa tâche sans attendre votre accord, si ses tâches automatiques sont activées.`)
  if (waits?.resultRequests.length) add("telegram", LightningIcon, "Vous envoie le résultat sur Telegram.")
  const outputs = steps.flatMap((step) => Object.keys(objectValue(step.output) ?? {}))
  if (outputs.length) add("output", TextAlignLeftIcon, `Garde comme résultat : ${[...new Set(outputs)].join(", ")}.`)
  if (steps.some((step) => { const server = objectValue(step.tool)?.server; return typeof server === "string" && !extensionOf(server) })) add("unknown", PlugIcon, "Si l’issue d’un appel d’outil est inconnue, l’exécution s’arrête et l’appel n’est jamais renvoyé.")
  if (asks.size) add("replay", RobotIcon, "Une étape de persona interrompue avant d’enregistrer sa réponse peut être refaite, et facturée de nouveau.")
  if (asks.size || models.size) add("cost", GaugeIcon, "Ses appels à un modèle peuvent être facturés.")
  const acts = steps.some((step) => "tool" in step || "agent" in step || "decide" in step || "call" in step) || !!waits?.autoStarts.length
  if (!acts && steps.length) add("none", ProhibitIcon, "N’appelle aucun outil et n’interroge aucun modèle.")
  const contract = callableContract(change.definition), before = change.base_definition ? callableContract(change.base_definition) : undefined
  if (contract) add("callable", LightningIcon, `Peut être lancé par ${list(contract.allow.map(nameOf), "ou")}${contract.pin.length ? ` ; ${list(contract.pin.map(nameOf))} ${contract.pin.length > 1 ? "l’ont" : "l’a"} comme outil direct` : ""}.`)
  else if (contract === undefined && before) add("callable", ProhibitIcon, "Plus aucun persona ne pourra le lancer.")
  const cap = objectValue(root.limits)?.runs_per_day
  if (typeof cap === "number" && Number.isSafeInteger(cap) && cap >= 1 && cap <= 1000) add("cap", GaugeIcon, <span data-run-cap>Tourne au plus {cap} {cap === 1 ? "exécution" : "exécutions"} par jour.</span>)
  return [...found.values()]
}

export function CardAbilities({ change }: { change: CardChange }) {
  const found = abilities(change)
  if (!found.length) return null
  const title = change.target_kind === "source" ? "Ce qu’elle peut faire" : "Ce qu’il peut faire"
  return (
    <section aria-label={title} className="flex flex-col gap-1.5">
      <p className="m-0 font-medium">{title}</p>
      <ul className="m-0 flex list-none flex-col gap-1.5 p-0">
        {found.map(({ key, icon: Icon, text }) => <li key={key} className="flex items-start gap-2 [overflow-wrap:anywhere]"><Icon aria-hidden className="mt-0.5 size-4 shrink-0 text-muted-foreground" /><span className="min-w-0">{typeof text === "string" ? typo(text) : text}</span></li>)}
      </ul>
    </section>
  )
}
