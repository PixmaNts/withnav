import { useMemo, useState, type ReactNode } from "react"
import { PlusIcon, TrashIcon, WarningIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Callout, Pill, plural } from "../../ui"
import type { AdminAssignment, AdminState } from "../admin-api"
import { DecisionTest, DecisionUses, DeclareDecision, speaksDecision, type DecisionUse } from "./decisions"
import { FieldError, Group, PageHead, SELECT } from "./parts"
import { API_LABEL, LAYER_APIS, modelProblem, roleLabel } from "./shared"

export type RolesProps = {
  state: AdminState
  agents: AdminAssignment[]
  layers: AdminAssignment[]
  defaultAgent: string
  workflowDecision: string
  replaceAgents: (next: AdminAssignment[]) => void
  replaceLayers: (next: AdminAssignment[]) => void
  replaceDefault: (next: string) => void
  replaceWorkflowDecision: (next: string) => void
  goModels: () => void
  busy: boolean
  /** Why a declaration may not write now, `null` when it may. */
  declareBlocked: string | null
  declareDecision: (use: DecisionUse, provider: string, model: string) => void
  onReplace: (alias: string) => void
  goRoles: () => void
  onSignedOut: () => void
}

/** One line of a group: what the choice is for, the choice, and what the page has to say about it. */
function Row({ what, sub, pick, note, bad, ...rest }: { what: ReactNode; sub?: ReactNode; pick?: ReactNode; note?: ReactNode; bad?: boolean } & Record<string, unknown>) {
  return (
    <div {...rest} data-tone={bad ? "bad" : undefined}
      className={cn("grid grid-cols-[minmax(0,1fr)] gap-x-4 gap-y-2 px-4 py-3 @3xl:grid-cols-[minmax(0,1fr)_minmax(0,1.5fr)_minmax(0,.9fr)] @3xl:items-center", bad && "bg-destructive/6 shadow-[inset_3px_0_0_var(--destructive)]")}>
      <div className="flex min-w-0 flex-col gap-0.5">
        <p className="m-0 font-medium">{what}</p>
        {sub && <p className="m-0 text-meta text-muted-foreground">{sub}</p>}
      </div>
      <div className="flex min-w-0 flex-col gap-2 @lg:flex-row">{pick}</div>
      <div className="flex min-w-0 flex-wrap items-center gap-2 text-meta text-muted-foreground">{note}</div>
    </div>
  )
}

export function RolesScreen({ state, agents, layers, defaultAgent, workflowDecision, replaceAgents, replaceLayers, replaceDefault, replaceWorkflowDecision, goModels, busy, declareBlocked, declareDecision, onReplace, goRoles, onSignedOut }: RolesProps) {
  const available = (model: { enabled: boolean; provider_enabled: boolean }) => model.enabled && model.provider_enabled
  const aliases = state.models.filter(available).map((model) => model.alias)
  // Each layer speaks one wire API; offering only the models that speak it avoids a refused save.
  const layerAliases: Record<string, string[]> = Object.fromEntries(
    Object.entries(LAYER_APIS).map(([layer, api]) => [layer, state.models.filter((model) => available(model) && model.api === api).map((model) => model.alias)]),
  )
  const decisionAliases = layerAliases.instinct
  const defaultAvailable = speaksDecision(state, state.workflow_decision_default)
  const savedInstinct = state.layers.find((layer) => layer.role === "instinct")?.model
  const instinctTest = (model: string) => (
    <DecisionTest label="la couche Décision" alias={model} unsaved={model !== savedInstinct} revision={state.revision} onSignedOut={onSignedOut} />
  )
  const variantsOf = (alias: string) => Object.keys(state.models.find((model) => model.alias === alias)?.variants ?? {})
  // A model its provider no longer announces fails at its next call even though the catalogue still declares it.
  const goneProblem = (alias: string) => {
    const gone = state.gone_models.find((entry) => entry.alias === alias)
    return gone ? `Disparu de ${state.providers.find((provider) => provider.id === gone.provider)?.label?.trim() || gone.provider}` : null
  }
  const problemOf = (alias: string) => modelProblem(state.models, alias) ?? goneProblem(alias)
  const used = useMemo(() => new Set([...agents, ...layers].map((assignment) => assignment.model)), [agents, layers])
  const [newRole, setNewRole] = useState("")
  const [newModel, setNewModel] = useState("")
  const [newVariant, setNewVariant] = useState("")
  const [roleError, setRoleError] = useState<string | null>(null)

  const addRole = () => {
    const role = newRole.trim()
    const model = newModel || aliases[0] || ""
    if (!role) {
      setRoleError("Nommez le rôle avant de l’ajouter.")
      return
    }
    if (agents.some((agent) => agent.role === role)) {
      setRoleError(`Le rôle ${role} existe déjà : modifiez son modèle dans la liste.`)
      return
    }
    if (!model) {
      setRoleError("Aucun modèle activé à affecter : déclarez-en un d’abord.")
      return
    }
    replaceAgents([...agents, { role, model, variant: newVariant.trim() || undefined }])
    setNewRole("")
    setNewVariant("")
    setRoleError(null)
  }

  const toModels = (label: string) => (
    <button type="button" className="cursor-pointer border-0 bg-transparent p-0 text-info hover:underline pointer-coarse:min-h-11" onClick={goModels}>{label}</button>
  )
  const noVariant = (assignment: AdminAssignment) => variantsOf(assignment.model).length === 0 && !assignment.variant
  const generated = (alias: string) => {
    const provider = state.models.find((model) => model.alias === alias)?.provider
    return state.providers.find((entry) => entry.id === provider)?.catalog_format === "omniroute"
  }
  const variantReason = (assignment: AdminAssignment) => {
    if (!noVariant(assignment)) return null
    return generated(assignment.model)
      ? <span>Le catalogue OmniRoute fournit les variantes de ce modèle. {toModels("Déclarer les vôtres")}</span>
      : <span>Ce modèle n’a aucune variante. {toModels("Ajouter une variante")}</span>
  }

  /** A model select and its variant select: changing the model drops a variant the new model does not declare. */
  const pick = (kind: "rôle" | "couche", assignment: AdminAssignment, options: string[], id: string, set: (next: AdminAssignment) => void) => {
    const label = roleLabel(assignment.role)
    const variants = variantsOf(assignment.model)
    return (
      <>
        <select id={`${id}-model`} aria-label={`Modèle ${kind === "rôle" ? "du rôle" : "de la couche"} ${label}`} className={cn(SELECT, "@lg:flex-1")} value={assignment.model}
          onChange={(event) => {
            const model = event.target.value
            const keep = assignment.variant && variantsOf(model).includes(assignment.variant) ? assignment.variant : undefined
            set({ ...assignment, model, variant: keep })
          }}>
          {!options.includes(assignment.model) && <option value={assignment.model}>{assignment.model} (indisponible)</option>}
          {options.map((alias) => <option key={alias} value={alias}>{alias}</option>)}
        </select>
        <select id={`${id}-variant`} aria-label={`Variante ${kind === "rôle" ? "du rôle" : "de la couche"} ${label}`} className={cn(SELECT, "@lg:w-28 @lg:shrink-0")}
          value={assignment.variant ?? ""} disabled={noVariant(assignment)}
          onChange={(event) => set({ ...assignment, variant: event.target.value || undefined })}>
          <option value="">—</option>
          {assignment.variant && !variants.includes(assignment.variant) && <option value={assignment.variant}>{assignment.variant}</option>}
          {variants.map((variant) => <option key={variant} value={variant}>{variant}</option>)}
        </select>
      </>
    )
  }

  const unavailable = (alias: string) => {
    const reason = problemOf(alias)
    return reason ? <Pill tone="bad" icon={<WarningIcon aria-hidden className="size-3" />}>{reason}</Pill> : null
  }

  const layerRow = (role: string, what: string, sub: ReactNode, absent = "Non configurée : le rôle par défaut s’applique.") => {
    const index = layers.findIndex((layer) => layer.role === role)
    const layer = layers[index]
    const options = layerAliases[role] ?? aliases
    if (!layer) {
      return (
        <Row key={role} data-layer-absent={role} what={what} sub={sub}
          pick={<p className="m-0 self-center text-meta text-muted-foreground">{absent}</p>}
          note={<>
            <Button size="sm" variant="outline" className="h-auto min-h-8 max-w-full shrink whitespace-normal" disabled={!options.length}
              onClick={() => replaceLayers([...layers, { role, model: options[0] }])}>
              <PlusIcon aria-hidden />Ajouter la couche {roleLabel(role)}
            </Button>
            {!options.length && (
              <span>Aucun modèle activé dont l’API est « {API_LABEL[LAYER_APIS[role] as keyof typeof API_LABEL]} ». {toModels("Choisir le type d’un modèle")}</span>
            )}
          </>} />
      )
    }
    return (
      <Row key={role} data-layer={role} what={what} sub={sub} bad={problemOf(layer.model) !== null}
        pick={pick("couche", layer, options, `layer-${role}`, (next) => replaceLayers(layers.map((entry, at) => (at === index ? next : entry))))}
        note={<>
          {unavailable(layer.model)}
          {variantReason(layer)}
          {role === "instinct" && instinctTest(layer.model)}
          <Button size="sm" variant="ghost" className="ml-auto" aria-label={`Retirer la couche ${roleLabel(role)}`} data-action="remove-layer"
            onClick={() => replaceLayers(layers.filter((_, at) => at !== index))}>
            <TrashIcon aria-hidden />
          </Button>
        </>} />
    )
  }

  return (
    <div className="flex flex-col gap-4" data-screen-panel="roles">
      <PageHead title="Rôles" sub="Quel modèle fait quoi. Choisissez parmi les modèles activés de Modèles ; un rôle retiré revient à l’héritage décrit en bas de page." />

      <Group title="Conversation" help="Le modèle avec lequel chaque rôle parle et agit." data-section="admin-agents">
        <Row what={<label htmlFor="admin-default-agent">Rôle par défaut</label>} sub="Le rôle dont le modèle sert quand aucun autre n’est nommé."
          pick={<Input id="admin-default-agent" value={defaultAgent} onChange={(event: { target: { value: string } }) => replaceDefault(event.target.value)} />} />
        {agents.map((agent, index) => (
          <Row key={agent.role} data-agent={agent.role} what={roleLabel(agent.role)} sub={agent.role === defaultAgent ? "Rôle par défaut" : "Rôle"} bad={problemOf(agent.model) !== null}
            pick={pick("rôle", agent, aliases, `agent-${index}`, (next) => replaceAgents(agents.map((entry, at) => (at === index ? next : entry))))}
            note={<>
              {unavailable(agent.model)}
              {variantReason(agent)}
              <Button size="sm" variant="ghost" className="ml-auto" aria-label={`Retirer le rôle ${roleLabel(agent.role)}`} data-action="remove-agent"
                disabled={agent.role === defaultAgent} title={agent.role === defaultAgent ? "Le rôle par défaut ne peut pas être retiré." : undefined}
                onClick={() => replaceAgents(agents.filter((_, at) => at !== index))}>
                <TrashIcon aria-hidden />
              </Button>
            </>} />
        ))}
        <div className="flex flex-wrap items-end gap-2 px-4 py-3" data-section="admin-add-agent">
          <Field className="min-w-40">
            <FieldLabel htmlFor="admin-new-role">Nom du nouveau rôle</FieldLabel>
            <Input id="admin-new-role" value={newRole} placeholder="researcher" aria-invalid={roleError ? true : undefined} aria-describedby={roleError ? "admin-new-role-error" : undefined}
              onChange={(event: { target: { value: string } }) => { setNewRole(event.target.value); setRoleError(null) }} />
          </Field>
          <Field className="min-w-56 flex-1">
            <FieldLabel htmlFor="admin-new-role-model">Modèle du nouveau rôle</FieldLabel>
            <select id="admin-new-role-model" className={SELECT} value={newModel || aliases[0] || ""} onChange={(event) => setNewModel(event.target.value)}>
              {aliases.map((alias) => <option key={alias} value={alias}>{alias}</option>)}
            </select>
          </Field>
          <Field className="min-w-32">
            <FieldLabel htmlFor="admin-new-role-variant">Variante du nouveau rôle (facultatif)</FieldLabel>
            <Input id="admin-new-role-variant" value={newVariant} placeholder="high"
              onChange={(event: { target: { value: string } }) => setNewVariant(event.target.value)} />
          </Field>
          <Button size="sm" variant="outline" data-action="add-agent" onClick={addRole}>
            <PlusIcon aria-hidden />Ajouter le rôle
          </Button>
          {roleError && <div className="basis-full"><FieldError id="admin-new-role-error">{roleError}</FieldError></div>}
        </div>
      </Group>

      <Group title="Décision" help="Les choix rapides des flows de décision (moins d’une seconde). Facultatif." data-section="admin-layers">
        {layerRow("instinct", "Couche Décision (SystemOne)", "Juge les permissions et les petits choix pendant vos conversations ; elle n’est jamais un modèle de conversation.")}
        <Row data-section="admin-workflow-decision" what={<label htmlFor="admin-workflow-decision">Modèle de décision des workflows</label>}
          sub={<>Répond aux étapes <code className="font-mono">decide</code> des nouveaux workflows qui ne nomment aucun modèle.</>}
          pick={
            <select id="admin-workflow-decision" className={SELECT} value={workflowDecision} onChange={(event) => replaceWorkflowDecision(event.target.value)}>
              <option value="">Par défaut ({state.workflow_decision_default}{defaultAvailable ? "" : ", indisponible"})</option>
              {workflowDecision && !decisionAliases.includes(workflowDecision) && <option value={workflowDecision}>{workflowDecision} (indisponible)</option>}
              {decisionAliases.map((alias) => <option key={alias} value={alias}>{alias}</option>)}
            </select>
          }
          bad={workflowDecision === "" ? !defaultAvailable : problemOf(workflowDecision) !== null}
          note={<>
            {workflowDecision !== "" ? unavailable(workflowDecision) : (
              <span data-workflow-decision-default>
                {defaultAvailable
                  ? `Défaut intégré : ${state.workflow_decision_default}`
                  : `Le défaut intégré ${state.workflow_decision_default} n’est pas disponible dans votre catalogue : les propositions de workflow dont une étape decide ne nomme aucun modèle seront refusées tant que vous n’en choisissez pas un.`}
              </span>
            )}
            <DecisionTest label="le modèle de décision des workflows" alias={workflowDecision || state.workflow_decision_default}
              unsaved={workflowDecision !== (state.workflow_decision ?? "")} disabled={workflowDecision === "" && !defaultAvailable}
              revision={state.revision} onSignedOut={onSignedOut} />
          </>} />
        <p className="m-0 px-4 py-2.5 text-meta text-muted-foreground" data-section="admin-decision-help">
          Seuls les modèles activés dont le type d’API est « Décision » sont proposés ici.{" "}
          <button type="button" className="cursor-pointer border-0 bg-transparent p-0 text-info hover:underline" onClick={goModels}>Choisir le type d’un modèle</button>
        </p>
        <p className="m-0 px-4 py-2.5 text-meta text-muted-foreground">
          Les versions approuvées gardent le leur.
        </p>
        <DecisionUses state={state} busy={busy} onReplace={onReplace} goRoles={goRoles} />
        <DeclareDecision state={state} busy={busy} blocked={declareBlocked} onDeclare={declareDecision} goModels={goModels} />
      </Group>

      <Group title="Code" help="Pour les personas qui écrivent du code." data-section="admin-layer-code">
        {layerRow("reflex", "Complétion de code (FIM)", "Suggestions en ligne, remplissage au milieu.")}
      </Group>

      <Group title="Arrière-plan" help="Facultatif." data-section="admin-layer-background">
        {layerRow("metacognition", "Réflexion d’arrière-plan", "Facultatif : sans cette couche, le rôle par défaut s’applique.")}
        {layerRow("learning", "Apprentissage", <>Relit une fois chaque conversation terminée et en garde <a href="#memoire" className="text-info no-underline hover:underline">ce qui vaut la peine de vous connaître mieux</a>.</>, "Non configurée : le modèle du persona de la conversation est utilisé.")}
      </Group>

      <p className="m-0 text-meta text-muted-foreground">
        {plural(used.size, "modèle utilisé par les affectations", "modèles utilisés par les affectations")}. Les personas
        choisissent le leur dans leur définition ; leurs conversations gardent celui qu’elles ont déjà.
      </p>
      <Callout tone="muted" title="Héritage">
        Une conversation garde le modèle qu’elle a choisi ; sinon la priorité est l’affectation du rôle, puis le modèle
        que nomme la définition du persona, puis le rôle par défaut. Un workflow garde le modèle de décision de sa version
        approuvée : changer le modèle de décision des workflows ne modifie que les nouvelles versions.
      </Callout>
    </div>
  )
}
