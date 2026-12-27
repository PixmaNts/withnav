import { useState } from "react"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { answerQuestion, Unknown, type SendAsk } from "./client"
import { why } from "./ask"
import { Reason } from "./words"

/** Bosco's question before something leaves: what the extension wrote stays in its boxes, whole. Closing it answers
 * nothing: it waits on Aujourd'hui (`later`). Once his agreement may have arrived without a reply, he can only ask what
 * became of it, with an answer that sends nothing. */
export function Send({ ask, answer, later, close }: { ask: SendAsk; answer: (send: boolean, never: boolean) => Promise<void>; later: () => void; close: () => void }) {
  const [lost, setLost] = useState(false)
  const [never, setNever] = useState(false)
  const [busy, setBusy] = useState(false)
  const [leaving, setLeaving] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const reply = async (send: boolean) => {
    setBusy(true); setLeaving(send); setError(null)
    try { await answer(send, send && never) } catch (e) {
      if (send && e instanceof Unknown) setLost(true); else setError(why(e))
      setBusy(false); setLeaving(false)
    }
  }
  const askAgain = async () => {
    setBusy(true); setError(null)
    try { await answer(false, false) } catch (e) { setError(why(e)); setBusy(false) }
  }
  const box = "m-0 max-w-full rounded-lg border bg-muted/40 px-3 py-2 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]"
  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) { if (lost) close(); else later() } }}>
      <DialogContent className="max-h-[calc(100dvh-1.5rem)] w-[calc(100vw-1.5rem)] max-w-lg grid-cols-[minmax(0,1fr)] overflow-auto" showCloseButton={false} data-section="extension-send">
        <DialogHeader><DialogTitle>{lost ? "Résultat inconnu" : "Envoyer ?"}</DialogTitle><DialogDescription>{lost ? "Vous avez répondu « Envoyer » et la réponse de Bosco s’est perdue : la demande est peut-être partie." : leaving ? "Envoi en cours : la demande est peut-être déjà partie." : "Rien n’est encore parti."}</DialogDescription></DialogHeader>
        {ask.changed && !lost && !leaving && <p role="status" className="m-0 font-medium">Votre accord ne vaut plus pour cet envoi : rien n’est parti. Relisez.</p>}
        <dl className="m-0 flex min-w-0 flex-col gap-2 [&_dd]:m-0 [&_dt]:text-meta [&_dt]:text-muted-foreground [&>div]:min-w-0 [&>div]:[overflow-wrap:anywhere]">
          <div><dt>Extension</dt><dd className="font-medium">{ask.extension}</dd></div>
          <div><dt>Bouton</dt><dd className="font-medium">{ask.button}</dd></div>
          <div><dt>Vers</dt><dd className="font-medium">{ask.target}</dd></div>
          {ask.request && ask.request.secrets.length > 0 && <div><dt>Avec votre clé</dt>{ask.request.secrets.map((s) => <dd key={s.header} className="font-medium">En-tête {s.header} : {[s.before, `votre secret « ${s.secret} »`, s.after].filter(Boolean).join(" + ")} (sa valeur n’est pas montrée)</dd>)}</div>}
        </dl>
        <section aria-label="Contenu envoyé" className="flex min-w-0 flex-col gap-2">
          <h3 className="m-0 font-medium">{lost ? "Contenu que vous aviez lu" : "Contenu envoyé, en entier"}</h3>
          {ask.fields.length === 0 && <p className="m-0">Aucun contenu.</p>}
          {ask.fields.map((field) => (
            <div key={field.name} className="min-w-0">
              <p className="m-0 font-mono text-meta text-muted-foreground [overflow-wrap:anywhere]">{field.name}</p>
              {/* Apart from the name, which could say the same words. */}
              {field.data && <p className="m-0 text-meta italic text-muted-foreground">Données, écrites en JSON :</p>}
              <pre className={box}>{field.value}</pre>
            </div>
          ))}
        </section>
        {!lost && <label className="flex items-start gap-2">
          <input type="checkbox" className="mt-1 size-4 shrink-0 accent-primary" checked={never} onChange={(e) => setNever(e.target.checked)} />
          <span>Ne plus demander<span className="block text-meta text-muted-foreground">{ask.request
            ? <>Ce bouton enverra ensuite sans rien montrer, à toute adresse couverte par « {ask.request.covers} », avec n’importe quel contenu, tant que l’extension ne change pas. {ask.request.covers.includes("*") ? "Chaque * désigne n’importe quel élément à cette place ; les paramètres après « ? » sont libres." : "Les paramètres après « ? » sont libres."} Retenu seulement si l’adresse répond. À retirer dans Administration › Droits.</>
            : "Ce bouton enverra ensuite sans rien montrer, quel que soit le contenu, tant que l’extension et l’outil ne changent pas. Retenu seulement si l’outil répond. À retirer dans Administration › Droits."}</span></span>
        </label>}
        {error && <div role="alert" className="text-destructive"><Reason text={error} /></div>}
        <DialogFooter>
          {lost ? <>
            <Button type="button" variant="outline" disabled={busy} onClick={close}>Fermer</Button>
            <Button type="button" disabled={busy} onClick={() => void askAgain()}>{busy ? "Un instant…" : "Demander à Bosco ce qu’il en est"}</Button>
          </> : <>
            <Button type="button" variant="outline" disabled={busy} onClick={() => void reply(false)}>Ne pas envoyer</Button>
            <Button type="button" disabled={busy} onClick={() => void reply(true)}>{busy ? "Un instant…" : "Envoyer"}</Button>
          </>}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

/** A send that waits, on Aujourd'hui: read and answered there, after a reload or a restart too. */
export function Waiting({ ask, answered }: { ask: SendAsk; answered: (outcome: { text: string; bad: boolean }) => void }) {
  const [open, setOpen] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const answer = async (send: boolean, never: boolean) => {
    const done = await answerQuestion(ask.id, send, never)
    setOpen(false)
    const said = done.ask ? "Le contenu a changé : rien n’est parti. Relisez la nouvelle demande." : (done.warn ?? ([done.sent, done.said].filter(Boolean).join(" ") || "C’est fait."))
    answered({ text: said, bad: !!done.warn })
  }
  return (
    <div data-section="today-send" className="flex flex-col gap-2 rounded-xl border border-warn bg-card p-4 [overflow-wrap:anywhere]">
      <p className="m-0 font-medium">{ask.extension} attend votre accord pour envoyer</p>
      <p className="m-0 text-muted-foreground">« {ask.button} » vers {ask.target}</p>
      {ask.lost && <p className="m-0">Bosco a redémarré et n’a plus le fichier : déposez-le de nouveau sur la page de l’app.</p>}
      {error && <div role="alert" className="text-destructive"><Reason text={error} /></div>}
      <Button size="sm" variant="outline" className="self-start" onClick={() => ask.lost ? void answer(false, false).catch((e) => setError(why(e))) : setOpen(true)}>{ask.lost ? "Retirer" : "Voir la demande"}</Button>
      {open && <Send ask={ask} answer={answer} later={() => setOpen(false)} close={() => setOpen(false)} />}
    </div>
  )
}
