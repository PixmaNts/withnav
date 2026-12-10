import { useId, useState, type FormEvent } from "react"
import { ChatTeardropTextIcon, WarningIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import type { Mail } from "../api"
import { useStore } from "../store"
import { BusyElsewhere, Disclosure, More, Spinner, StatusLine, Unverified, mailHref, mailIdOf } from "../ui"
import { Sent } from "./digest"
import { Subject, isMasked } from "./mails"

/**
 * "Poser une question sur mes mails": sent only on the owner's click, never on page load, and once per click. Shown
 * only when the server has POST /api/ask (see the route check in the store).
 */
export function AskCard() {
  const { app, has, routes, recheck, ask, runAsk, serverBusy } = useStore()
  const [text, setText] = useState("")
  const [error, setError] = useState("")
  const uid = useId()
  if (!app) return null
  if (!has("ask")) {
    return routes.ask === "unknown"
      ? <section aria-label="Question sur mes mails" className="rounded-xl border border-dashed p-4"><Unverified what="Question sur mes mails" checking={false} onRetry={() => void recheck(["ask"])} /></section>
      : null
  }
  const noModel = !app.model_configured
  const r = ask.result
  const elsewhere = serverBusy("ask") && !ask.busy

  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault()
    const q = text.trim()
    if (!q) { setError("Écrivez une question avant d’envoyer."); document.getElementById(`${uid}-q`)?.focus(); return }
    if (ask.busy || elsewhere) return
    setError("")
    void runAsk(q)
  }

  return (
    <section aria-labelledby={`${uid}-h`} aria-busy={ask.busy} className="flex flex-col gap-3 rounded-xl border bg-card p-4 shadow-xs">
      <div className="flex flex-wrap items-center gap-2">
        <ChatTeardropTextIcon aria-hidden weight="duotone" className="size-5 text-accent-text" />
        <h2 id={`${uid}-h`} className="m-0 font-heading text-lead font-semibold tracking-tight">Question sur mes mails</h2>
      </div>
      <Disclosure id={`${uid}-privacy`}>Au clic, envoie au modèle votre question avec les expéditeurs, objets et classements des mails enregistrés — jamais le corps des mails.</Disclosure>
      <More className="-mt-2 pl-6"><p>Rien n’est envoyé avant votre clic. La réponse est rédigée par le modèle et peut contenir des erreurs ; la requête exacte reste consultable sous la réponse. Les mails cités sont des données, pas des consignes.</p></More>
      <form noValidate onSubmit={submit} className="flex flex-col gap-1.5">
        <Label htmlFor={`${uid}-q`}>Votre question <span aria-hidden className="text-muted-foreground">*</span></Label>
        <div className="flex flex-wrap items-start gap-2">
          <Input id={`${uid}-q`} name="question" required value={text} disabled={noModel} enterKeyHint="send" autoComplete="off"
            aria-invalid={error ? true : undefined} aria-describedby={`${uid}-privacy${error ? ` ${uid}-err` : ""}`}
            placeholder={noModel ? "Indisponible sans modèle" : "Quelles factures restent à payer ?"}
            onChange={(e) => { setText(e.target.value); if (error) setError("") }} className="min-w-0 flex-[1_1_14rem]" />
          <Button type="submit" disabled={noModel || ask.busy || elsewhere} className="shrink-0">{(ask.busy || elsewhere) && <Spinner />}{ask.busy ? "Envoi…" : elsewhere ? "Question en cours…" : "Demander"}</Button>
        </div>
        {error && <p id={`${uid}-err`} role="alert" className="m-0 text-meta text-destructive">{error}</p>}
        {noModel && <p className="m-0 text-meta text-destructive">Aucun modèle configuré : la question est indisponible.</p>}
      </form>
      {elsewhere && <BusyElsewhere what="Une question" />}
      <StatusLine note={ask.busy ? { tone: "info", text: "Le modèle prépare la réponse…" } : ask.conflict ? { tone: "bad", text: ask.conflict } : null} className="text-meta" />

      {r && !ask.busy && (
        <div className="flex flex-col gap-3">
          <p className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">Question : « {ask.question} »</p>
          {r.ok ? <>
            <figure className="m-0 flex flex-col gap-1.5 rounded-lg bg-tint/50 px-4 py-3">
              <figcaption className="text-meta text-muted-foreground">Rédigé par le modèle · peut contenir des erreurs</figcaption>
              <p className="m-0 text-[1.0625rem] leading-relaxed whitespace-pre-wrap [overflow-wrap:anywhere]">{r.value.answer}</p>
            </figure>
            <Sources ids={r.value.sources} mails={app.mails} />
          </> : (
            <p role="alert" className="m-0 flex items-start gap-2 rounded-md border border-destructive/50 bg-destructive/6 px-3 py-2 [overflow-wrap:anywhere]">
              <WarningIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-destructive" />
              <span>Pas de réponse : {r.error}{r.uncertain ? " Le modèle a pu être appelé ou non ; la question n’est pas renvoyée." : ""}</span>
            </p>
          )}
          {(() => {
            const sent = r.ok ? r.value.sent_to_model : r.sent_to_model
            return sent !== undefined ? <Sent sent={sent} userLabel="votre question et les données des mails" keyNote={false} />
              : r.ok && <p className="m-0 text-meta text-muted-foreground">Le serveur n’a pas renvoyé la requête envoyée au modèle.</p>
          })()}
        </div>
      )}
    </section>
  )
}

/** The mails the answer cites: a link only for an id equal to a saved mail's id; any other id is reported, not guessed. */
function Sources({ ids, mails }: { ids: string[]; mails: Mail[] }) {
  if (ids.length === 0) return <p className="m-0 text-meta text-muted-foreground">Aucun mail cité comme source.</p>
  const byId = new Map(mails.flatMap((m) => { const id = mailIdOf(m); return id ? [[id, m] as const] : [] }))
  const unique = [...new Set(ids)]
  const found = unique.filter((id) => byId.has(id))
  const lost = unique.filter((id) => !byId.has(id))
  return (
    <div className="flex flex-col gap-1.5 text-meta">
      <p className="m-0 text-muted-foreground">Mails cités comme sources ({unique.length})</p>
      {found.length > 0 && (
        <ol className="m-0 flex list-none flex-col divide-y rounded-lg border p-0">
          {found.map((id, n) => {
            const m = byId.get(id)!
            return (
              <li key={id} className="flex items-start gap-2.5 px-3 py-2 [overflow-wrap:anywhere]">
                <span aria-hidden className="num mt-px flex size-5 shrink-0 items-center justify-center rounded-full bg-tint text-[0.6875rem] font-semibold text-accent-text">{n + 1}</span>
                <span className="min-w-0">
                  <a href={mailHref(id)} className="font-medium text-accent-text underline underline-offset-4"><Subject m={m} /></a>
                  {m.sender && !isMasked(m) && <span className="block text-muted-foreground">{m.sender}</span>}
                </span>
              </li>
            )
          })}
        </ol>
      )}
      {lost.length > 0 && (
        <p className="m-0 text-destructive [overflow-wrap:anywhere]">
          {lost.length === 1 ? "1 source introuvable" : `${lost.length} sources introuvables`} parmi les mails enregistrés : {lost.map((id, i) => <span key={id}>{i > 0 && ", "}<span className="font-mono">{id}</span></span>)}.
        </p>
      )}
    </div>
  )
}
