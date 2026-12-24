import { useState } from "react"
import { Button } from "@/components/ui/button"
import { EngineError, startRefusal, startWorkflow } from "./api"

/** « Lancer maintenant », for a scheduled workflow in service: one press, one run. */
export function RunNow({ id, onStarted, onSignedOut }: { id: string; onStarted: (run: string) => void; onSignedOut: () => void }) {
  const [busy, setBusy] = useState(false)
  const [said, setSaid] = useState<string | null>(null)
  const press = async () => {
    setBusy(true)
    setSaid(null)
    try {
      const started = await startWorkflow(id)
      setSaid(started.already ? "Une exécution lancée à la main est déjà là." : "Lancé.")
      onStarted(started.runId)
    } catch (error) {
      if (error instanceof EngineError && error.status === 401) onSignedOut()
      setSaid(startRefusal(error instanceof EngineError ? error.code : null))
    } finally { setBusy(false) }
  }
  return (
    <div data-section="run-now" className="flex flex-wrap items-center gap-2">
      <Button size="sm" variant="outline" disabled={busy} onClick={() => void press()}>Lancer maintenant</Button>
      {said && <span role="status" className="text-meta text-muted-foreground">{said}</span>}
    </div>
  )
}
