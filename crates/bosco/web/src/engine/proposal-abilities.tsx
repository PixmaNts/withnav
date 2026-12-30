import type { ReactNode } from "react"
import { BookOpenIcon, CalculatorIcon, CheckSquareIcon, GaugeIcon, HandPointingIcon, HourglassIcon, LightningIcon, PlugIcon, ProhibitIcon, RepeatIcon, RobotIcon, SparkleIcon, TextAlignLeftIcon, type Icon } from "@phosphor-icons/react"
import { agentAsks, agentToolActsOutside, agentToolWords, appInServer, callableContract, decisions, proposedSource, taskWaits, undescribed, type AgentAsk, type Reading, type Step } from "./definition"
import { typo, words } from "../display/values"
import { plural } from "../ui"
import { loopTotals } from "./loop-words"
import { nameOf } from "./persona-names"
import { objectValue } from "../json"

/**
 * What approving a version lets it do, in short sentences Bosco derives from the definition: never from what its
 * author says of it. The exact facts stand folded under them.
 */
type Ability = { icon: Icon; text: ReactNode; key: string }

const list = (names: string[], last = "et") => names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} ${last} ${names[names.length - 1]}`
const B = ({ children }: { children: ReactNode }) => <strong className="font-semibold">{children}</strong>

/** A value a definition always writes the same, as it reads; else the expression that gives it, as it is written. */
const written = (expression: unknown) => /^'([^'\\]*)'$/.exec(String(expression))?.[1] ?? String(expression)

/** How long a `schedule` step holds the run. */
function wait({ in_minutes: total, at: instant }: NonNullable<Step["schedule"]>): string {
  if (total) {
    const parts = [[Math.floor(total / 1440), "jour"], [Math.floor(total % 1440 / 60), "heure"], [total % 60, "minute"]] as const
    return `Attend ${list(parts.filter(([n]) => n > 0).map(([n, unit]) => plural(n, unit)))} avant de continuer.`
  }
  const at = /^'([^'\\]*)'$/.exec(String(instant))?.[1]
  const day = at && words(at)
  return `Attend ${day && day !== at ? `jusqu’au ${day}` : "jusqu’à une date connue à ce moment-là"} avant de continuer.`
}

const ceilings = (ask: AgentAsk) =>
  `${ask.maxTurns === 1 ? "un seul tour" : `${ask.maxTurns} tours au plus`}, ${plural(ask.maxOutputTokens, "jeton")} de réponse, ${ask.timeoutS} s${ask.result ? ", réponse redemandée deux fois au plus" : ""}`

function abilities(reading: Reading): Ability[] {
  const change = reading.change, definition = reading.proposed
  if (change.target_kind === "source") {
    const source = proposedSource(reading)
    return source ? [
      { key: "read", icon: BookOpenIcon, text: <>Lit <B>{source.url}</B>, sans rien y envoyer.</> },
      { key: "program", icon: CalculatorIcon, text: "Trie la réponse avec un petit programme, sans fichier ni réseau." },
      { key: "event", icon: LightningIcon, text: <>Prévient les workflows qui attendent <B>{source.eventKind}</B>.</> },
    ] : []
  }
  const { root, steps } = definition
  const persona = nameOf(root.persona ?? "")
  const asks = new Map(agentAsks(definition).map((ask) => [ask.step, ask]))
  const models = new Map(decisions(definition).map((decision) => [decision.step, decision]))
  const waits = taskWaits(definition)
  const several = steps.some((step) => step.loop)
  const often = (has: (step: Step) => boolean) => (several ? 2 : steps.filter(has).length)
  const found = new Map<string, Ability>()
  const add = (key: string, icon: Icon, text: ReactNode) => { if (!found.has(key)) found.set(key, { key, icon, text }) }
  for (const step of steps) {
    const { id, tool, task, ask, seen } = step
    if (tool?.native) {
      if (tool.native === "fetch") add("fetch", BookOpenIcon, "Lit des pages web, sur les seuls sites écrits dans sa définition.")
      else add("files", BookOpenIcon, `Lit des fichiers du dossier de travail de ${persona}.`)
    } else if (tool && appInServer(String(tool.server))) {
      const writes = tool.access !== "read"
      add(`mcp:${tool.server}/${tool.name}`, PlugIcon, <>{writes ? "Écrit dans" : "Lit dans"} l’app <B>{appInServer(String(tool.server))}</B> (action <B>{tool.name}</B>).</>)
    } else if (tool) add(`mcp:${tool.server}/${tool.name}`, PlugIcon, <>Appelle l’outil <B>{tool.name}</B> du serveur <B>{tool.server}</B>, au nom de {persona}, si une règle écrite l’autorise.</>)
    const agent = asks.get(id)
    if (agent) {
      const outside = agent.tools.filter((tool) => agentToolActsOutside(tool) && !change.reading_tools?.includes(tool))
      if (agent.tools.length) add(`agent:${id}`, RobotIcon, <>Fait travailler {persona} avec {agent.tools.length > 1 ? "les outils" : "l’outil"} {agent.tools.map(agentToolWords).join(", ")}{typo(" : ")}{ceilings(agent)}.{outside.length > 0 && <span className="text-destructive"> Avec {list(outside.map(agentToolWords))}, il peut agir à l’extérieur.</span>}</>)
      else add(`agent:${id}`, RobotIcon, `Demande une réponse à ${persona}, sans lui donner d’outil : ${ceilings(agent)}.`)
    }
    const decision = models.get(id)
    if (decision) add(`decide:${decision.model}`, SparkleIcon, `Pose une question à un modèle (${decision.model}).`)
    if (step.transform) add("transform", CalculatorIcon, "Fait un calcul, sans fichier ni réseau.")
    const choose = ask?.choose
    if (choose) add(`ask:${id}`, HandPointingIcon, `S’arrête pour vous faire choisir un élément, ou aucun, dans « ${choose.from.split(".").pop()} » (20 au plus). « Aucun », une question expirée ou une liste vide suivent le chemin « aucun »${ask.on_refused.length ? "" : ", qui ne fait rien"}.`)
    if (ask?.options) add(`ask:${id}`, HandPointingIcon, `S’arrête pour vous demander de choisir : ${list(ask.options, "ou")}. Refuser ou laisser la question expirer suit le chemin du refus${ask.on_refused.length ? "" : ", qui ne fait rien"}.`)
    const create = task?.create
    if (create) {
      const to = create.assignee.startsWith("persona:") ? nameOf(create.assignee.slice(8)) : "vous"
      const keys = Object.entries(create.waiting_for ?? {}).map(([key, expression]) => `${key} : ${written(expression)}`)
      if (keys.length) add(`wait:${id}`, HourglassIcon, `Crée une tâche « En attente » pour ${to}, reconnue par ${keys.join(", ")}. Elle attend qu’un workflow la retrouve, ou que ${to === "vous" ? "vous la terminiez" : "quelqu’un la termine"}.`)
      const one = often((other) => other.task?.create?.assignee === create.assignee) < 2
      if (!keys.length) add(`create:${to}`, CheckSquareIcon, `Crée ${one ? "une tâche" : "des tâches"} pour ${to}.`)
    }
    if (task?.update) add("update", CheckSquareIcon, "Fait avancer une tâche existante.")
    if (task?.find || step.find_tasks) add("find", BookOpenIcon, "Cherche parmi vos tâches.")
    if (seen) add(`seen:${seen.set}`, RepeatIcon, `Se souvient de ce qu’il a déjà vu (${seen.set}).`)
    const { schedule, loop, call } = step
    if (schedule) add(`schedule:${id}`, HourglassIcon, wait(schedule))
    if (loop) add(`loop:${id}`, RepeatIcon, `Recommence pour chaque élément : ${loopTotals(loop.do, loop.max).replace(/^Au/, "au")}`)
    if (call) {
      const sent = Object.entries(call.arguments).map(([name, expression]) => `${name} = ${expression}`).join(", ")
      add(`call:${call.workflow}:${sent}`, LightningIcon, <>Lance le workflow <B>{call.workflow}</B>{sent && ` avec ${sent}`}.</>)
    }
  }
  for (const { persona: alone } of waits.autoStarts) add(`auto:${alone}`, RobotIcon, `${nameOf(alone)} commencera sa tâche sans attendre votre accord, si ses tâches automatiques sont activées.`)
  if (waits.resultRequests.length) add("telegram", LightningIcon, "Vous envoie le résultat sur Telegram.")
  const outputs = steps.flatMap((step) => Object.keys(step.output ?? {}))
  if (outputs.length) add("output", TextAlignLeftIcon, `Garde comme résultat : ${[...new Set(outputs)].join(", ")}.`)
  if (steps.some(({ tool }) => tool?.server && !appInServer(tool.server))) add("unknown", PlugIcon, "Si l’issue d’un appel d’outil est inconnue, l’exécution s’arrête et l’appel n’est jamais renvoyé.")
  if (asks.size) add("replay", RobotIcon, "Une étape de persona interrompue avant d’enregistrer sa réponse peut être refaite, et facturée de nouveau.")
  if (asks.size || models.size) add("cost", GaugeIcon, "Ses appels à un modèle peuvent être facturés.")
  // Nothing is claimed absent when a part of the definition is one this page cannot read.
  const acts = steps.some((step) => step.tool || step.agent || step.decide || step.call) || waits.autoStarts.length > 0 || undescribed(definition).length > 0
  if (!acts && steps.length) add("none", ProhibitIcon, "N’appelle aucun outil et n’interroge aucun modèle.")
  const contract = callableContract(definition), before = change.base_definition ? callableContract(reading.base) : undefined
  if (contract) add("callable", LightningIcon, `Peut être lancé par ${list(contract.allow.map(nameOf), "ou")}${contract.pin.length ? ` ; ${list(contract.pin.map(nameOf))} ${contract.pin.length > 1 ? "l’ont" : "l’a"} comme outil direct` : ""}.`)
  else if (before) add("callable", ProhibitIcon, "Plus aucun persona ne pourra le lancer.")
  const cap = objectValue(root.limits)?.runs_per_day
  if (typeof cap === "number") add("cap", GaugeIcon, <span data-run-cap>Tourne au plus {cap} {cap === 1 ? "exécution" : "exécutions"} par jour.</span>)
  return [...found.values()]
}

export function ProposalAbilities({ reading }: { reading: Reading }) {
  const found = abilities(reading)
  if (!found.length) return null
  const title = reading.change.target_kind === "source" ? "Ce qu’elle peut faire" : "Ce qu’il peut faire"
  return (
    <section aria-label={title} className="flex flex-col gap-1.5">
      <p className="m-0 font-medium">{title}</p>
      <ul className="m-0 flex list-none flex-col gap-1.5 p-0">
        {found.map(({ key, icon: Icon, text }) => <li key={key} className="flex items-start gap-2 [overflow-wrap:anywhere]"><Icon aria-hidden className="mt-0.5 size-4 shrink-0 text-muted-foreground" /><span className="min-w-0">{typeof text === "string" ? typo(text) : text}</span></li>)}
      </ul>
    </section>
  )
}
