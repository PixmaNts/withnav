// Test support: an administration state written as flat lists, answered in the shape the service sends.
type Raw = Record<string, any>

export function wire(body: unknown): unknown {
  const flat = body as Raw | null
  if (!flat || !Array.isArray(flat.providers) || !Array.isArray(flat.models)) return body
  const byRole = (list: Raw[] = []) => Object.fromEntries(list.map(({ role, ...assignment }) => [role, assignment]))
  // A vanished model's list wins over the one its row states.
  const used = [...flat.models, ...(flat.gone_models ?? [])].map((model: Raw) => [model.alias, model.used_by ?? []])
  return {
    revision: `sha256:${flat.revision}`,
    catalogue: {
      providers: Object.fromEntries(flat.providers.map(({ id, header_names, credential: _, models: __, ...provider }: Raw) =>
        [id, { ...provider, ...(header_names?.length ? { headers: Object.fromEntries(header_names.map((name: string) => [name, null])) } : {}) }])),
      models: flat.models.map(({ alias: _, provider_enabled: __, used_by: ___, ...model }: Raw) => model),
    },
    assignments: { default_agent: flat.default_agent, agents: byRole(flat.agents), layers: byRole(flat.layers), workflow_decision: flat.workflow_decision ?? undefined },
    credentials: Object.fromEntries(flat.providers.map((provider: Raw) => [provider.id, provider.credential])),
    used_by: Object.fromEntries(used),
    gone: (flat.gone_models ?? []).map((model: Raw) => model.alias),
    workflow_decision_default: flat.workflow_decision_default ?? "",
    changed_at: flat.changed_at,
    version: flat.version,
  }
}
