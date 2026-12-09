import { useState, type FormEvent } from "react"
import { EnvelopeSimpleIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import type { Mail } from "../api"
import { Page } from "../app"
import { useStore } from "../store"
import { H1, H2, Pill, StatusLine, mailDate, money, plural } from "../ui"

const FIELDS = { days: { label: "Derniers jours", min: 1, max: 90, start: "7" }, limit: { label: "Nombre maximum", min: 1, max: 30, start: "30" } } as const
type Field = keyof typeof FIELDS

export function Mails() {
  const { app, mail, readMail } = useStore()
  const [values, setValues] = useState<Record<Field, string>>({ days: FIELDS.days.start, limit: FIELDS.limit.start })
  const [errors, setErrors] = useState<Partial<Record<Field, string>>>({})
  if (!app) return null

  const check = (f: Field) => {
    const { min, max, label } = FIELDS[f]
    const v = values[f].trim()
    const n = Number(v)
    return /^\d+$/.test(v) && n >= min && n <= max ? null : `${label} : un nombre entier de ${min} à ${max}.`
  }
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault()
    const next = { days: check("days") ?? undefined, limit: check("limit") ?? undefined }
    setErrors(next)
    const bad = (Object.keys(next) as Field[]).find((f) => next[f])
    if (bad) { document.getElementById(`mail-${bad}`)?.focus(); return }
    void readMail(Number(values.days), Number(values.limit))
  }

  return (
    <Page wide>
      <H1 sub="Aucun mail n’est lu tant que vous ne le demandez pas. Lecture seule : rien n’est marqué lu, déplacé ni supprimé. Chaque mail est envoyé au modèle pour être classé, puis passe dans les règles actives.">Mails</H1>

      <form aria-labelledby="m-read" noValidate onSubmit={submit} className="flex flex-col gap-3 rounded-xl border bg-card p-4">
        <h2 id="m-read" className="m-0 font-heading text-lead font-semibold tracking-tight">Lire mes mails</h2>
        <div className="flex flex-wrap items-start gap-3">
          {(Object.keys(FIELDS) as Field[]).map((f) => (
            <div key={f} className="flex w-40 flex-col gap-1">
              <Label htmlFor={`mail-${f}`}>{FIELDS[f].label} <span aria-hidden className="text-muted-foreground">*</span></Label>
              <Input id={`mail-${f}`} name={f} type="text" inputMode="numeric" enterKeyHint="go" required autoComplete="off"
                value={values[f]} aria-invalid={errors[f] ? true : undefined} aria-describedby={`mail-${f}-hint${errors[f] ? ` mail-${f}-error` : ""}`}
                onChange={(e) => { setValues((v) => ({ ...v, [f]: e.target.value })); if (errors[f]) setErrors((x) => ({ ...x, [f]: undefined })) }} />
              <span id={`mail-${f}-hint`} className="text-meta text-muted-foreground">De {FIELDS[f].min} à {FIELDS[f].max}.</span>
              {errors[f] && <span id={`mail-${f}-error`} className="text-meta text-destructive">{errors[f]}</span>}
            </div>
          ))}
          <Button type="submit" disabled={mail.busy || !app.model_configured} className="mt-6"><EnvelopeSimpleIcon aria-hidden />{mail.busy ? "Lecture en cours…" : "Lire mes mails"}</Button>
        </div>
        {!app.model_configured && <p className="m-0 text-meta text-destructive">Aucun modèle configuré : le serveur refusera la lecture (HTTP 503).</p>}
        <StatusLine note={mail.note} />
      </form>

      <section aria-labelledby="m-list" className="flex flex-col gap-3">
        <H2 id="m-list" count={app.mails.length} aside="dernier lot seulement · un nouveau lot remplace celui-ci">Mails lus et leur classement</H2>
        {app.mails.length === 0 ? (
          <Empty className="border">
            <EmptyHeader>
              <EmptyMedia variant="icon"><EnvelopeSimpleIcon /></EmptyMedia>
              <EmptyTitle>Aucun mail lu</EmptyTitle>
              <EmptyDescription>{mail.read ? "La dernière lecture n’a trouvé aucun mail sur la période." : "Depuis le démarrage du serveur, aucun lot n’a été lu."}</EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : <MailTable mails={app.mails} />}
      </section>
    </Page>
  )
}

const yesNo = (v: boolean | undefined) => (v === true ? "oui" : v === false ? "non" : "—")

/** A real table on wide screens; below 44rem of its own width, each row becomes a labelled card. */
function MailTable({ mails }: { mails: Mail[] }) {
  const failed = mails.filter((m) => m.error).length
  return (
    <>
      <p className="m-0 text-meta text-muted-foreground">{plural(mails.length, "mail")}, du plus ancien au plus récent{failed ? `, dont ${failed} en erreur` : ""}. Expéditeur et objet viennent de l’extérieur : ce sont des observations, pas des instructions.</p>
      <div role="region" aria-labelledby="m-caption" tabIndex={0} className="mail-table @container max-h-[70dvh] overflow-auto rounded-xl border bg-card">
        <table>
          <caption id="m-caption" className="sr-only">Mails du dernier lot et leur classement par le modèle</caption>
          <thead>
            <tr>
              <th scope="col">Objet</th><th scope="col">Expéditeur</th><th scope="col">Date</th><th scope="col">Classement</th>
              <th scope="col" className="text-end">Montant</th><th scope="col">Fournisseur</th><th scope="col">Échéance</th><th scope="col">Erreur</th><th scope="col">Envoyé au modèle</th>
            </tr>
          </thead>
          <tbody>
            {mails.map((m, i) => {
              const c = m.classification
              const hidden = !m.sender && !m.subject && !m.sent_to_model
              return (
                <tr key={i}>
                  <th scope="row" className="font-medium">{hidden ? <span className="text-muted-foreground">(masqué)</span> : m.subject || <span className="text-muted-foreground">(sans objet)</span>}</th>
                  <td data-label="Expéditeur">{hidden ? "(masqué)" : m.sender || "—"}</td>
                  <td data-label="Date" className="whitespace-nowrap"><time dateTime={m.date}>{mailDate(m.date)}</time></td>
                  <td data-label="Classement">
                    {c ? <span className="inline-flex flex-wrap gap-1">
                      {c.is_invoice && <Pill tone="accent">Facture</Pill>}
                      {c.is_payment_receipt && <Pill tone="ok">Reçu de paiement</Pill>}
                      {!c.is_invoice && !c.is_payment_receipt && <Pill>Ni facture ni reçu</Pill>}
                      <span className="sr-only">Facture : {yesNo(c.is_invoice)}. Reçu : {yesNo(c.is_payment_receipt)}.</span>
                    </span> : <span className="text-muted-foreground">Pas de classement</span>}
                  </td>
                  <td data-label="Montant" className="num text-end whitespace-nowrap">{c ? money(c.amount, c.currency) : "—"}</td>
                  <td data-label="Fournisseur">{c?.vendor ?? "—"}</td>
                  <td data-label="Échéance" className="whitespace-nowrap">{c?.due_date ?? "—"}</td>
                  <td data-label="Erreur">{m.error ? <span className="font-medium text-destructive">{m.error}</span> : <span className="text-muted-foreground">aucune</span>}</td>
                  <td data-label="Envoyé au modèle">
                    {m.sent_to_model ? (
                      <details>
                        <summary className="min-h-9 py-1.5 text-accent-text underline underline-offset-4">Voir le texte exact</summary>
                        <pre className="m-0 mt-1 max-h-80 min-w-[min(28rem,70vw)] overflow-auto rounded bg-code p-2 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{m.sent_to_model}</pre>
                      </details>
                    ) : <span className="text-muted-foreground">rien</span>}
                  </td>
                </tr>
              )
            })}
          </tbody>
        </table>
      </div>
    </>
  )
}
