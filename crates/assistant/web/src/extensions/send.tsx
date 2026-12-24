import { useState } from "react"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import type { SendAsk } from "./client"
import { why } from "./ask"
import { Reason } from "./words"

/** Bosco's question before something leaves: what the extension wrote stays in its boxes, whole. */
export function Send({ ask, answer }: { ask: SendAsk; answer: (send: boolean, never: boolean) => Promise<void> }) {
  const [never, setNever] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const reply = async (send: boolean) => {
    setBusy(true); setError(null)
    try { await answer(send, send && never) } catch (e) { setError(why(e)); setBusy(false) }
  }
  const box = "m-0 max-w-full rounded-lg border bg-muted/40 px-3 py-2 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]"
  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) void reply(false) }}>
      <DialogContent className="max-h-[calc(100dvh-1.5rem)] w-[calc(100vw-1.5rem)] max-w-lg grid-cols-[minmax(0,1fr)] overflow-auto" showCloseButton={false} data-section="extension-send">
        <DialogHeader><DialogTitle>Envoyer ?</DialogTitle><DialogDescription>Rien n’est encore parti.</DialogDescription></DialogHeader>
        {ask.changed && <p role="status" className="m-0 font-medium">Votre accord ne vaut plus pour cet envoi : rien n’est parti. Relisez.</p>}
        <dl className="m-0 flex min-w-0 flex-col gap-2 [&_dd]:m-0 [&_dt]:text-meta [&_dt]:text-muted-foreground [&>div]:min-w-0 [&>div]:[overflow-wrap:anywhere]">
          <div><dt>Extension</dt><dd className="font-medium">{ask.extension}</dd></div>
          <div><dt>Bouton</dt><dd className="font-medium">{ask.button}</dd></div>
          <div><dt>Vers</dt><dd className="font-medium">{ask.target}</dd></div>
        </dl>
        <section aria-label="Contenu envoyé" className="flex min-w-0 flex-col gap-2">
          <h3 className="m-0 font-medium">Contenu envoyé, en entier</h3>
          {ask.fields.length === 0 && <p className="m-0">Aucun contenu.</p>}
          {ask.fields.map((field) => (
            <div key={field.name} className="min-w-0">
              <p className="m-0 font-mono text-meta text-muted-foreground [overflow-wrap:anywhere]">{field.name}{field.data && " (données)"}</p>
              <pre className={box}>{field.value}</pre>
            </div>
          ))}
        </section>
        <label className="flex items-start gap-2">
          <input type="checkbox" className="mt-1 size-4 shrink-0 accent-primary" checked={never} onChange={(e) => setNever(e.target.checked)} />
          <span>Ne plus demander<span className="block text-meta text-muted-foreground">Ce bouton enverra ensuite sans rien montrer, quel que soit le contenu, tant que l’extension et l’outil ne changent pas. À retirer dans Administration › Droits.</span></span>
        </label>
        {error && <div role="alert" className="text-destructive"><Reason text={error} /></div>}
        <DialogFooter>
          <Button type="button" variant="outline" disabled={busy} onClick={() => void reply(false)}>Ne pas envoyer</Button>
          <Button type="button" disabled={busy} onClick={() => void reply(true)}>{busy ? "Un instant…" : "Envoyer"}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
