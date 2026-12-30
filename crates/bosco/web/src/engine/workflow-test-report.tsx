import type { TestCaseResult, TestMismatch, TestReport } from "./api"

/** The last test-case report of a workflow proposal: what the cases expected and what the simulated run gave. */

const VERDICT_FR = { pass: "Réussi", fail: "Échec", partial: "Partiel" } as const

const PATH_FR: Record<string, string> = { state: "état final", tasks: "tâches créées", event: "événement" }

function whatFr(m: TestMismatch): string {
  if (m.code === "fixture_missing") return `Résultat simulé manquant pour l'étape ${m.path.replace(/^fixtures\//, "")}`
  if (m.code === "fixture_invalid") return `Résultat simulé inutilisable pour l'étape ${m.path.replace(/^fixtures\//, "")}`
  if (m.path.startsWith("outputs/")) return `Sortie ${m.path.slice("outputs/".length)}`
  return PATH_FR[m.path] ?? m.path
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

export function WorkflowTestReport({ report }: { report: TestReport }) {
  return (
    <section data-test-report aria-label="Cas de test" className="flex flex-col gap-2 rounded-lg border bg-background p-3">
      <p className="m-0 font-medium">
        Cas de test : {report.passed} réussi{report.passed > 1 ? "s" : ""}, {report.failed} en échec, {report.partial} partiel{report.partial > 1 ? "s" : ""}
      </p>
      <p data-test-disclaimer className="m-0 text-meta text-muted-foreground">
        Les réponses des modèles et des outils sont simulées : ce test vérifie l'enchaînement, pas la qualité des réponses.
      </p>
      <ol className="m-0 flex list-none flex-col gap-2 p-0">
        {report.cases.map((result) => <CaseLine key={result.index} result={result} />)}
      </ol>
    </section>
  )
}
