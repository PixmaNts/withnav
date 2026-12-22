import { useState } from "react"
import { Button } from "@/components/ui/button"
import { EngineError, rerunTestCases, type EngineCard, type TestCaseResult, type TestMismatch, type TestReport } from "./api"

/** The last test-case report of a workflow proposal: what the cases expected and what the simulated run gave. */

const VERDICT_FR = { pass: "Réussi", fail: "Échec", partial: "Partiel" } as const

const PATH_FR: Record<string, string> = { state: "état final", tasks: "tâches créées", event: "événement" }

function whatFr(m: TestMismatch): string {
  if (m.code === "fixture_missing") return `Résultat simulé manquant pour l'étape ${m.path.replace(/^fixtures\//, "")}`
  if (m.code === "fixture_invalid") return `Résultat simulé inutilisable pour l'étape ${m.path.replace(/^fixtures\//, "")}`
  if (m.path.startsWith("outputs/")) return `Sortie ${m.path.slice("outputs/".length)}`
  return PATH_FR[m.path] ?? m.path
}

const RERUN_REFUSED: Record<string, string> = {
  no_kept_cases: "les cas ne sont plus gardés (le serveur a redémarré) : demandez au Coordinateur de les relancer.",
  preview_in_progress: "un autre test ou une prévisualisation est en cours : réessayez dans un instant.",
  card_not_pending: "cette proposition n'est plus en attente.",
  card_expired: "cette proposition a expiré.",
  stale_base: "le workflow a changé depuis cette proposition.",
  change_invalid: "cette proposition n'est plus valide.",
}

function rerunErrorFr(error: unknown): string {
  if (error instanceof EngineError) {
    if (error.code && RERUN_REFUSED[error.code]) return RERUN_REFUSED[error.code]
    if (error.status === 401) return "session expirée : re-pairez le navigateur pour relancer les cas."
    return `relance indisponible (${error.code ?? error.message})`
  }
  return "relance indisponible"
}

function CaseLine({ result }: { result: TestCaseResult }) {
  return (
    <li data-test-case={result.verdict} className="flex flex-col gap-1">
      <p className="m-0">
        <strong>{VERDICT_FR[result.verdict]}</strong> · {result.name ?? `Cas ${result.index + 1}`}
      </p>
      {result.steps.length > 0 && (
        <p className="m-0 text-meta text-muted-foreground">Étapes : {result.steps.join(" → ")}{result.steps_truncated ? " …" : ""}</p>
      )}
      {result.partial && (
        <p data-test-partial className="m-0 text-meta">Arrêté avant l'étape {result.partial.step} : elle ne peut pas être simulée.</p>
      )}
      {result.warnings.map((w) => (
        <p key={`${w.code}:${w.path}`} data-test-warning className="m-0 text-meta text-muted-foreground">
          {w.code === "unused_fixture"
            ? `Résultat simulé ignoré : aucune étape ${w.path.replace(/^fixtures\//, "")}`
            : w.path}
        </p>
      ))}
      {result.mismatches.map((m) => (
        <p key={`${m.code}:${m.path}`} data-test-mismatch className="m-0 text-meta">
          {whatFr(m)}
          {m.expected !== undefined && <> · attendu : <code>{m.expected}</code></>}
          {m.got !== undefined && <> · obtenu : <code>{m.got}</code></>}
        </p>
      ))}
    </li>
  )
}

/** The report with its re-run; a card read that brings a newer report remounts it (keyed on `ran_at` by the caller). */
export function WorkflowTestReport({ card, report: kept }: { card: EngineCard; report: TestReport }) {
  const [fresh, setFresh] = useState<TestReport | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const report = fresh ?? kept
  const rerun = async () => {
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      setFresh(await rerunTestCases(card))
    } catch (failure) {
      setError(rerunErrorFr(failure))
    } finally {
      setBusy(false)
    }
  }
  return (
    <section data-test-report aria-label="Cas de test" className="flex flex-col gap-2 rounded-lg border bg-background p-3">
      <p className="m-0 font-medium">
        Cas de test : {report.passed} réussi{report.passed > 1 ? "s" : ""}, {report.failed} en échec, {report.partial} partiel{report.partial > 1 ? "s" : ""}
      </p>
      <p data-test-disclaimer className="m-0 text-meta text-muted-foreground">
        Les réponses des modèles et des outils sont simulées : ce test vérifie l'enchaînement, pas la qualité des réponses.
      </p>
      <div className="flex flex-wrap items-center gap-2">
        <Button size="sm" variant="outline" data-action="test-rerun" disabled={busy} onClick={() => void rerun()}>
          Relancer les cas
        </Button>
        {error && <p data-test-rerun-error role="alert" className="m-0 text-meta text-destructive">Relance impossible : {error}</p>}
      </div>
      <ol className="m-0 flex list-none flex-col gap-2 p-0">
        {report.cases.map((result) => <CaseLine key={result.index} result={result} />)}
      </ol>
    </section>
  )
}
