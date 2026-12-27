import { useEffect, useState } from "react"
import { Badge } from "@/components/ui/badge"
import { personaWorkflowTools, type WorkflowTool } from "./conversation-client"
import { nameOf } from "./persona-names"

type Read = { status: "loading" } | { status: "error" } | { status: "ready"; tools: WorkflowTool[] }

/** What a tool is, in the owner's words: a pinned workflow names its id, the two generic tools say what they do. */
function markerOf(tool: WorkflowTool): string {
  if (tool.kind === "pinned") return `workflow : ${tool.workflow ?? tool.name}`
  if (tool.kind === "search") return "recherche de workflows"
  if (tool.kind === "call") return "appel de workflow"
  return tool.kind
}

/**
 * The workflow tools `persona`'s model receives in a conversation started now. They belong to no definition (the
 * rights above never list them): the engine offers them to a persona that may call at least one approved workflow, so
 * the owner could not otherwise see what a pin or an allow list changed for the model. Read-only: nothing here grants
 * or removes a tool, and the engine checks each call again.
 */
export function WorkflowTools({ persona, onUnauthorized }: { persona: string; onUnauthorized: () => void }) {
  const [read, setRead] = useState<Read>({ status: "loading" })
  useEffect(() => {
    let live = true
    setRead({ status: "loading" })
    personaWorkflowTools(persona, onUnauthorized).then(
      (tools) => { if (live) setRead({ status: "ready", tools }) },
      () => { if (live) setRead({ status: "error" }) },
    )
    return () => { live = false }
  }, [persona, onUnauthorized])
  const who = nameOf(persona)
  return (
    <div role="group" aria-label="Outils de workflows" data-section="workflow-tools" className="flex flex-col gap-2 rounded-xl border bg-card px-3 py-2.5">
      <div className="flex flex-wrap items-baseline gap-x-2.5 gap-y-1">
        <span className="font-semibold">Workflows</span>
        <span className="text-meta text-muted-foreground">Ce que le modèle de {who} reçoit en plus de ses droits</span>
      </div>
      {read.status === "loading" && <p className="m-0 text-meta text-muted-foreground">Lecture…</p>}
      {read.status === "error" && <p className="m-0 text-meta text-destructive">Outils de workflows illisibles.</p>}
      {read.status === "ready" && read.tools.length === 0 && (
        <p className="m-0 text-meta text-muted-foreground">Aucun workflow appelable : ce persona ne reçoit aucun outil de workflow.</p>
      )}
      {read.status === "ready" && read.tools.length > 0 && (
        <ul aria-label={`Outils de workflows de ${who}`} className="m-0 flex list-none flex-col gap-2 p-0">
          {read.tools.map((t) => (
            <li key={t.name} data-tool={t.name} data-kind={t.kind} className="flex flex-col gap-0.5">
              <span className="flex flex-wrap items-center gap-2">
                <code className="font-mono [overflow-wrap:anywhere]">{t.name}</code>
                <Badge variant="outline">{markerOf(t)}</Badge>
              </span>
              <span className="text-meta text-muted-foreground [overflow-wrap:anywhere]">{t.description}</span>
            </li>
          ))}
        </ul>
      )}
      <p className="m-0 text-meta text-muted-foreground">Épingler un workflow le met sous la main du modèle ; il ne donne aucun droit de l’exécuter. Les autres workflows autorisés se trouvent à la demande.</p>
    </div>
  )
}
