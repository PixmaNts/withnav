import { useState } from "react"
import { CheckIcon, SpinnerGapIcon, WarningIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { EngineError } from "../api"
import { testDecisionModel, type AdminState, type DecisionTestReason } from "../admin-api"
import { FoldSummary, ConsumerLinks, FieldError, SELECT } from "./parts"
import { aliasFor, describe, roleLabel, findModel, isOn, namedBy, providerDrafts } from "./shared"

/** The assignment a decision model is declared for. */
export type DecisionUse = "instinct" | "workflow"

/** Whether a decision can be taken on `alias` now: declared, of the decision type and switched on. */
export const speaksDecision = (state: AdminState, alias: string) =>
  state.catalogue.models.some((model) => aliasFor(model.provider, model.model) === alias && model.api === "systemone" && isOn(state.catalogue, model))

const REASON: Record<DecisionTestReason, string> = {
  unknown_alias: "Ce modèle n’est pas dans le catalogue enregistré. Choisissez-en un autre, ou déclarez-le ci-dessous.",
  not_decision_model: "Ce modèle n’est pas de type « Décision ». Changez son type d’API dans Modèles, ou choisissez-en un autre.",
  disabled: "Ce modèle ou son fournisseur est désactivé. Activez-le dans Modèles ou Fournisseurs.",
  no_key: "Aucune clé pour son fournisseur. Enregistrez-la dans Fournisseurs.",
  timeout: "Pas de réponse en 10 secondes. Réessayez, ou choisissez un modèle ou un fournisseur plus rapide.",
  invalid_answer: "La réponse n’a pas la forme d’une décision : ce modèle ne parle sans doute pas SystemOne. Choisissez-en un autre.",
  wrong_answer: "La réponse est bien formée mais fausse à la question de contrôle. Réessayez, ou choisissez un autre modèle.",
  provider_unavailable: "Le fournisseur n’a pas répondu correctement. Vérifiez son adresse et sa clé dans Fournisseurs, puis réessayez.",
}

/** « Tester » for one decision choice: asks the saved model, never an unsaved one. */
export function DecisionTest({ label, alias, unsaved, disabled, revision, onSignedOut }: {
  label: string
  alias: string
  unsaved: boolean
  disabled?: boolean
  revision: string
  onSignedOut: () => void
}) {
  const [running, setRunning] = useState(false)
  const [result, setResult] = useState<{ key: string; ok: boolean; text: string } | null>(null)
  // A result belongs to the model and the settings it was asked with.
  const key = `${alias}@${revision}`
  const run = async () => {
    setRunning(true)
    setResult(null)
    try {
      const test = await testDecisionModel(alias)
      const time = test.elapsed_ms > 0 ? ` (${test.elapsed_ms} ms)` : ""
      setResult({
        key, ok: test.ok,
        text: test.ok ? `Réponse correcte en ${test.elapsed_ms} ms.` : `${(test.reason && REASON[test.reason]) || "Le test a échoué."}${time}`,
      })
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) {
        onSignedOut()
        return
      }
      const busy = error instanceof EngineError && error.code === "test_running"
      setResult({ key, ok: false, text: busy ? "Un autre test est en cours : réessayez dans quelques secondes." : `Test impossible (${describe(error)}). Réessayez.` })
    } finally {
      setRunning(false)
    }
  }
  return (
    <>
      <Button size="sm" variant="outline" aria-label={`Tester ${label}`} disabled={running || unsaved || disabled} onClick={() => void run()}>
        {running && <SpinnerGapIcon aria-hidden className="animate-spin motion-reduce:animate-none" />}{running ? "Test…" : "Tester"}
      </Button>
      {unsaved && <span>Enregistrez les rôles pour tester ce choix.</span>}
      {!unsaved && result?.key === key && (
        <span role="status" data-decision-test className="flex basis-full items-start gap-1.5">
          {result.ok ? <CheckIcon aria-hidden className="mt-0.5 size-3.5 shrink-0 text-ok" /> : <WarningIcon aria-hidden className="mt-0.5 size-3.5 shrink-0 text-destructive" />}
          <span>{result.text}</span>
        </span>
      )}
    </>
  )
}

/** The approved workflows that decide on each decision model, with the one way to move them: the replacement dialog. */
export function DecisionUses({ state, busy, onReplace, goRoles }: { state: AdminState; busy: boolean; onReplace: (alias: string) => void; goRoles: () => void }) {
  const used = state.catalogue.models
    .filter((model) => model.api === "systemone")
    .map((model) => aliasFor(model.provider, model.model))
    .map((alias) => ({ alias, workflows: namedBy(state, alias).filter((entry) => entry.startsWith("workflow ")) }))
    .filter((model) => model.workflows.length > 0)
  return (
    <div className="flex flex-col gap-2 px-4 py-3 text-meta" data-section="admin-decision-uses">
      <p className="m-0 font-medium">Workflows approuvés et leur modèle de décision</p>
      {used.length === 0 && <p className="m-0 text-muted-foreground">Aucun workflow approuvé n’utilise de modèle de décision.</p>}
      {used.map(({ alias, workflows }) => (
        <div key={alias} className="flex flex-wrap items-center gap-2">
          <p className="m-0 min-w-0 flex-[1_1_14rem]"><code className="font-mono">{alias}</code> : <ConsumerLinks entries={workflows} goRoles={goRoles} /></p>
          <Button size="sm" variant="outline" disabled={busy} aria-label={`Remplacer ${alias} par…`} onClick={() => onReplace(alias)}>Remplacer par…</Button>
        </div>
      ))}
    </div>
  )
}

/** Declare a decision model and assign it, without leaving Rôles. */
export function DeclareDecision({ state, busy, blocked, onDeclare, goModels }: {
  state: AdminState
  busy: boolean
  /** Why nothing may be written now, `null` when it may. */
  blocked: string | null
  onDeclare: (use: DecisionUse, provider: string, model: string) => void
  goModels: () => void
}) {
  // Open from the start when there is nothing to choose; afterwards the owner opens and closes it.
  const [initiallyOpen] = useState(() => !state.catalogue.models.some((model) => model.api === "systemone" && isOn(state.catalogue, model)))
  const [use, setUse] = useState<DecisionUse>("instinct")
  const [alias, setAlias] = useState("")
  const [provider, setProvider] = useState("")
  const [remote, setRemote] = useState("")
  const [error, setError] = useState<string | null>(null)
  // A model something already uses keeps its type: turning it into a decision model would break that use.
  const candidates = state.catalogue.models
    .map((model) => ({ ...model, alias: aliasFor(model.provider, model.model) }))
    .filter((model) => namedBy(state, model.alias).length === 0 && state.catalogue.providers[model.provider]?.enabled && !(model.api === "systemone" && model.enabled))
  const connections = providerDrafts(state.catalogue).filter((entry) => entry.enabled)
  const declared = candidates.find((model) => model.alias === alias)
  const connection = provider || connections[0]?.id || ""

  const submit = () => {
    const target = declared ?? { provider: connection, model: remote.trim() }
    if (!target.provider || !target.model) {
      setError("Choisissez un modèle, ou une connexion et son identifiant distant.")
      return
    }
    const wanted = aliasFor(target.provider, target.model)
    const existing = findModel(state.catalogue, wanted)
    if (existing && existing.api !== "systemone" && namedBy(state, wanted).length > 0) {
      setError(`Le modèle ${wanted} sert déjà (${namedBy(state, wanted).map(roleLabel).join(", ")}) : il ne peut pas devenir un modèle de décision.`)
      return
    }
    setError(null)
    onDeclare(use, target.provider, target.model)
  }

  return (
    <details className="px-4 py-3" data-section="admin-declare-decision" open={initiallyOpen}>
      <FoldSummary>Déclarer un autre modèle de décision</FoldSummary>
      <div className="mt-2 flex flex-wrap items-end gap-2">
        <Field className="min-w-0 flex-[1_1_14rem]">
          <FieldLabel htmlFor="admin-declare-model">Modèle à déclarer</FieldLabel>
          <select id="admin-declare-model" className={SELECT} value={declared ? alias : ""} onChange={(event) => { setAlias(event.target.value); setError(null) }}>
            <option value="">Saisir un identifiant distant…</option>
            {candidates.map((model) => <option key={model.alias} value={model.alias}>{model.alias}</option>)}
          </select>
        </Field>
        {!declared && (
          <>
            <Field className="min-w-0 flex-[1_1_10rem]">
              <FieldLabel htmlFor="admin-declare-provider">Connexion du modèle</FieldLabel>
              <select id="admin-declare-provider" className={SELECT} value={connection} onChange={(event) => { setProvider(event.target.value); setError(null) }}>
                {connections.map((entry) => <option key={entry.id} value={entry.id}>{entry.label?.trim() || entry.id}</option>)}
              </select>
            </Field>
            <Field className="min-w-0 flex-[1_1_14rem]">
              <FieldLabel htmlFor="admin-declare-remote">Identifiant distant du modèle</FieldLabel>
              <Input id="admin-declare-remote" className="font-mono" value={remote}
                onChange={(event: { target: { value: string } }) => { setRemote(event.target.value); setError(null) }} />
            </Field>
          </>
        )}
        <Field className="min-w-0 flex-[1_1_10rem]">
          <FieldLabel htmlFor="admin-declare-use">À utiliser pour</FieldLabel>
          <select id="admin-declare-use" className={SELECT} value={use} onChange={(event) => setUse(event.target.value as DecisionUse)}>
            <option value="instinct">Couche Décision</option>
            <option value="workflow">Décision des workflows</option>
          </select>
        </Field>
        <Button size="sm" variant="outline" disabled={busy || blocked !== null} onClick={submit}>Déclarer et utiliser</Button>
      </div>
      {error && <div className="mt-2"><FieldError id="admin-declare-error">{error}</FieldError></div>}
      {blocked && (
        <p className="m-0 mt-2 text-meta text-muted-foreground" data-declare-blocked>
          {blocked}{" "}
          <button type="button" className="cursor-pointer border-0 bg-transparent p-0 text-info hover:underline pointer-coarse:min-h-11" onClick={goModels}>Voir Modèles</button>
        </p>
      )}
    </details>
  )
}
