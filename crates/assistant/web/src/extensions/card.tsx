import { useEffect, useState, type ReactNode } from "react"
import { BookOpenIcon, ChatCircleTextIcon, CheckIcon, DatabaseIcon, FileIcon, FlowArrowIcon, HardDrivesIcon, KeyIcon, PaperPlaneTiltIcon, PlugsIcon, ProhibitIcon, SquaresFourIcon, SunHorizonIcon, WarningIcon, type Icon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Seg } from "@/components/seg"
import { Button } from "@/components/ui/button"
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select"
import { DisplayView } from "../display/display"
import { typo, visible } from "../display/values"
import type { CardChoice, EngineCard } from "../engine/api"
import { Callout, Loading, More, plural } from "../ui"
import { why } from "./ask"
import { picturesOf, readCard, type Ability, type DataEffect, type ExtensionCard, type FileChange, type Shown } from "./client"
import { Reason } from "./words"

const ICONS: Record<string, Icon> = { risk: WarningIcon, page: SquaresFourIcon, today: SunHorizonIcon, web: BookOpenIcon, machine: HardDrivesIcon, tool: PlugsIcon, send: PaperPlaneTiltIcon, workflow: FlowArrowIcon, none: ProhibitIcon, key: KeyIcon, message: ChatCircleTextIcon, file: FileIcon, data: DatabaseIcon }

/** What an extension may do, in the sentences Bosco writes from its manifest. */
export function Abilities({ all }: { all: Ability[] }) {
  return (
    <ul className="m-0 flex list-none flex-col gap-1.5 p-0">{all.map((a, i) => {
      const Sign = ICONS[a.about] ?? DatabaseIcon
      return <li key={i} className="flex gap-2.5"><Sign aria-hidden className={cn("mt-0.5 size-4 shrink-0", a.warn ? "text-warn" : "text-muted-foreground")} /><span className={cn("min-w-0 [overflow-wrap:anywhere]", a.warn && "font-medium")}>{a.warn && <span className="sr-only">Attention : </span>}{typo(a.text)}</span></li>
    })}</ul>
  )
}

/** The words of each way to approve, the same as Telegram's buttons. */
export function choiceFr(option: string, card: EngineCard) {
  if (option === "approve_tried") return "Approuver, avec les données déjà lues"
  if (option === "approve_erase") return "Retirer et effacer ses données"
  if (card.options.includes("approve_erase")) return "Retirer, garder ses données de côté"
  return card.options.length > 1 ? "Approuver, sans les données déjà lues" : "Approuver"
}

const FROM_FR: Record<string, string> = { real: "Calculé à l’instant avec vos vraies sources", blank: "Calculé à l’instant avec les vraies sources, sans aucune de vos données", test: "Exemple sur des données inventées pour l’essai", empty: "Au premier jour, avant d’avoir rien lu" }
const from = ({ from }: Shown, { tried, made_up, withheld }: ExtensionCard["evidence"]) => {
  if (from === "real" && withheld.length) return `Calculé à l’instant avec vos données, sans joindre ${withheld.join(", ")} : vous ne l’avez pas encore approuvé${made_up ? ". Une partie des données a été saisie par le Coordinateur, pas lue dans un fichier" : ""}`
  return from !== "real" || !tried ? FROM_FR[from] : made_up ? "Calculé à l’instant ; une partie des données a été saisie par le Coordinateur, pas lue dans un fichier" : "Calculé à l’instant avec vos vraies sources et les fichiers déjà lus"
}

/**
 * The card of an extension: what he will see, the figure he can check, what it may do, then its code, folded. The
 * buttons come once all of it is there: he never approves what the page could not show.
 */
export function ExtensionRequest({ card, sending, onAnswer }: { card: EngineCard; sending: boolean; onAnswer: (choice: CardChoice) => void }) {
  const [read, setRead] = useState<ExtensionCard | null>(null)
  const [error, setError] = useState<string | null>(null)
  useEffect(() => {
    let live = true
    readCard(card.id).then((c) => { if (live) setRead(c) }, (e) => { if (live) setError(why(e)) })
    return () => { live = false }
  }, [card.id, card.binding])
  const does = <p className="m-0 text-lead font-semibold [overflow-wrap:anywhere]">{typo(visible(card.change!.does ?? card.change!.sentence))}</p>
  const refuse = <Button size="sm" variant="outline" data-action="card-refuse" disabled={sending} onClick={() => onAnswer("refuse")}>Refuser</Button>
  if (!read) return <>{does}{error ? <Callout tone="bad" title="Ce que la carte propose n’a pas pu être lu"><Reason text={error} /></Callout> : <Loading rows={2} label="Lecture de la carte" />}{card.state === "pending" && <div>{refuse}</div>}</>
  const { evidence, removal, restores } = read
  // Neither a removal nor a return of data changes the program: its rights and code are not asked about.
  const same = removal || restores
  // What could leave his home is read before what the page looks like.
  const risks = same ? [] : read.abilities.filter((a) => a.about === "risk")
  return (
    <div className="@container flex min-w-0 flex-col gap-5">
      {does}
      {removal && <p className="m-0">Ses pages et ses cartes disparaissent. Pour ses données, c’est vous qui choisissez.</p>}
      {risks.map((risk) => <Callout key={risk.text} tone="warn" title="Vos données et l’extérieur">{typo(risk.text)}</Callout>)}
      {evidence.data && <Effect data={evidence.data} />}
      <Examples card={read} />
      {evidence.rehearsals.length > 0 && <Part title="L’essai des rendez-vous">{evidence.rehearsals.map((came) => <p key={came} className="m-0 [overflow-wrap:anywhere]">{typo(visible(came))}</p>)}</Part>}
      {evidence.totals.map((total) => (
        <Part key={total} title="À comparer avec ce que vous savez">
          <p className="m-0 text-lead font-semibold [overflow-wrap:anywhere]">{typo(visible(total))}</p>
          <p className="m-0 text-meta text-muted-foreground">Le Coordinateur a choisi cette ligne ; Bosco l’a trouvée sur la page, à ce montant exact.</p>
        </Part>
      ))}
      {!same && <Part title="Ce qu’elle peut faire">
        {read.base_version !== undefined && <p className="m-0 font-medium">
          {read.added.length ? <span className="text-warn">Ce changement lui permet en plus de : {read.added.join(" ; ")}.</span> : "Aucun droit ajouté par ce changement."}
          {read.dropped.length > 0 && <> Elle ne pourra plus : {read.dropped.join(" ; ")}.</>}
        </p>}
        <Abilities all={read.abilities.filter((a) => a.about !== "risk")} />
        {evidence.missing_secrets.length > 0 && <Callout tone="warn">Il lui faudra le secret « {evidence.missing_secrets.join(" », « ")} », à écrire dans Administration › Secrets.</Callout>}
        <p className="m-0 text-meta text-muted-foreground">Phrases écrites par Bosco d’après ce que l’extension déclare ; tout le reste lui est refusé.</p>
      </Part>}
      {!same && <Code files={read.files} change={read.base_version !== undefined} tests={evidence.tests} unproven={evidence.unproven} />}
      {card.state === "pending" && (
        <div className="flex flex-wrap items-center gap-2">
          {card.options.map((option, i) => (
            <Button key={option} size="sm" variant={i === 0 ? "default" : "outline"} data-action="card-approve" data-option={option} disabled={sending} className="h-auto min-h-8 whitespace-normal" onClick={() => onAnswer(option)}>
              {i === 0 && !removal && <CheckIcon aria-hidden />}{choiceFr(option, card)}
            </Button>
          ))}
          {refuse}
        </div>
      )}
      {!same && <p className="m-0 text-meta text-muted-foreground">Pour changer quelque chose, dites-le au Coordinateur. Empreinte de la version : <code className="font-mono">{card.change!.proposed_hash.slice(0, 8)}</code></p>}
    </div>
  )
}

/** What his answer does to the data, what goes first, with some of the rows it is about. */
const Effect = ({ data }: { data: DataEffect }) => (
  <Callout tone={data.changes.some((c) => c.warn) ? "warn" : "muted"} title={data.title}>
    <ul className="m-0 flex list-none flex-col gap-2 p-0 text-foreground">{data.changes.map((change) => (
      <li key={change.text} className="min-w-0 [overflow-wrap:anywhere]">{typo(visible(change.text))}
        {change.rows.length > 0 && <ul className="m-0 mt-1 flex list-none flex-col gap-1 border-l-2 pl-3 text-meta text-muted-foreground">{change.rows.map((row, i) => <li key={i}>{visible(row)}</li>)}</ul>}
      </li>
    ))}</ul>
  </Callout>
)

const Part = ({ title, children }: { title: string; children: ReactNode }) => <section className="flex min-w-0 flex-col gap-2"><h3 className="m-0 font-medium">{title}</h3>{children}</section>

/** The longest name that still fits a row of buttons on a phone; the names of tests are whole sentences. */
const SHORT = 14

/** What he will see: his real page first, then the stories of the tests, then the first day. */
function Examples({ card }: { card: ExtensionCard }) {
  const [at, setAt] = useState(0)
  const rank: Record<string, number> = { real: 0, blank: 1, test: 2, empty: 3 }
  const shows = [...card.evidence.shows].sort((a, b) => (rank[a.from] ?? 3) - (rank[b.from] ?? 3))
  const shown = shows[at]
  if (!shown) return null
  const several = shows.filter((s) => s.from === "real").length > 1
  const twice = (s: Shown) => shows.filter((other) => other.label === s.label).length > 1
  const label = (s: Shown) => (s.from === "blank" ? `Sans vos données : ${s.display.title}` : s.from === "real" ? (several ? s.display.title : "Votre page") : twice(s) ? `${s.label} : ${s.display.title}` : s.label)
  const options = shows.map((s, i) => ({ value: String(i), label: label(s) }))
  return (
    <Part title="Ce que vous verrez">
      {shows.length > 1 && (shows.length <= 3 && options.every((o) => o.label.length <= SHORT)
        ? <Seg label="Exemples" value={String(at)} onChange={(v) => setAt(Number(v))} options={options} />
        : <NativeSelect aria-label="Exemples" className="w-full max-w-lg" value={String(at)} onChange={(e) => setAt(Number(e.currentTarget.value))}>{options.map((o) => <NativeSelectOption key={o.value} value={o.value}>{o.label}</NativeSelectOption>)}</NativeSelect>)}
      <div className="max-h-[36rem] overflow-auto rounded-lg border border-dashed bg-background p-3">
        <p className="m-0 mb-3 text-meta text-muted-foreground">{from(shown, card.evidence)}</p>
        <DisplayView display={shown.display} images={picturesOf(shown.display)} fold={12} />
      </div>
    </Part>
  )
}

function Code({ files, change, tests, unproven }: { files: FileChange[]; change: boolean; tests: string[]; unproven: string[] }) {
  const count = change ? plural(files.length, "fichier changé", "fichiers changés") : plural(files.length, "fichier")
  return (
    <More label={`Le code : ${[count, tests.length && plural(tests.length, "essai réussi", "essais réussis"), unproven.length && plural(unproven.length, "essai qui ne vérifie rien", "essais qui ne vérifient rien")].filter(Boolean).join(", ")}`} className="max-w-none">
      {tests.length > 0 && <p className="m-0">Essais réussis : {tests.map(visible).join(" ; ")}.</p>}
      {unproven.length > 0 && <p className="m-0">Joués sans rien vérifier : {unproven.map(visible).join(" ; ")}.</p>}
      {files.map((file) => <div key={file.name} className="min-w-0"><p className="m-0 mb-1 font-mono">{file.name}{file.text === undefined ? " (retiré)" : change && file.old === undefined ? " (nouveau)" : ""}</p><Diff text={file.text ?? ""} old={file.old} />
        {file.text !== undefined && file.old !== undefined && <More label="Voir le fichier entier" className="max-w-none"><Diff text={file.text} /></More>}
        {file.old !== undefined && <More label="Voir le fichier d’avant" className="max-w-none"><Diff text={file.old} /></More>}</div>)}
    </More>
  )
}

/** Past this many pairs of lines the comparison would hold the page still: the file is then shown whole. */
const COMPARED = 1_000_000

/** Lines added and removed, by the longest common run of lines, with two lines around each change. */
function Diff({ text, old }: { text: string; old?: string }) {
  const box = "m-0 max-h-96 overflow-auto rounded-lg border bg-background p-3 font-mono text-meta leading-snug text-foreground"
  const b = text ? text.trimEnd().split("\n") : [], a = old?.trimEnd().split("\n")
  if (!a || a.length * b.length > COMPARED) return <pre className={box}>{visible(text.trimEnd())}</pre>
  const run = Array.from({ length: a.length + 1 }, () => new Uint16Array(b.length + 1))
  for (let i = a.length - 1; i >= 0; i--) for (let j = b.length - 1; j >= 0; j--) run[i][j] = a[i] === b[j] ? run[i + 1][j + 1] + 1 : Math.max(run[i + 1][j], run[i][j + 1])
  const lines: { sign: "+" | "-" | " "; text: string }[] = []
  for (let i = 0, j = 0; i < a.length || j < b.length;) {
    if (i < a.length && j < b.length && a[i] === b[j]) { lines.push({ sign: " ", text: b[j++] }); i++ }
    else if (j < b.length && (i >= a.length || run[i][j + 1] > run[i + 1][j])) lines.push({ sign: "+", text: b[j++] })
    else lines.push({ sign: "-", text: a[i++] })
  }
  const near = lines.map((_, i) => lines.slice(Math.max(0, i - 2), i + 3).some((l) => l.sign !== " "))
  return (
    <pre className={box}>{lines.map((l, i) => near[i]
      ? <span key={i} className={cn("block", l.sign === "+" && "bg-ok/12", l.sign === "-" && "bg-destructive/12")}>{l.sign} {visible(l.text)}</span>
      : near[i - 1] && <span key={i} className="block text-muted-foreground">⋯</span>)}</pre>
  )
}
