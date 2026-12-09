import { useState, type FormEvent } from "react"
import { EnvelopeSimpleIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import type { Mail } from "../api"
import { Page } from "../app"
import { useStore } from "../store"
import { H1, H2, Pill, StatusLine, mailDate, money, plural, stamp } from "../ui"

const FIELDS = { days: { label: "Derniers jours", min: 1, max: 90, start: "7" }, limit: { label: "Maximum par dossier", min: 1, max: 30, start: "30" } } as const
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
      <H1 sub="Aucun mail n’est lu tant que vous ne le demandez pas. Lecture seule : rien n’est marqué lu, déplacé ni supprimé. Chaque mail est envoyé au modèle pour être classé, puis passe dans les règles actives. Les mails lus s’ajoutent d’une lecture à l’autre et sont enregistrés.">Mails</H1>

      <form aria-labelledby="m-read" noValidate onSubmit={submit} className="flex flex-col gap-3 rounded-xl border bg-card p-4">
        <h2 id="m-read" className="m-0 font-heading text-lead font-semibold tracking-tight">Lire mes mails</h2>
        <div className="flex flex-wrap items-start gap-3">
          {(Object.keys(FIELDS) as Field[]).map((f) => (
            <div key={f} className="flex w-40 flex-col gap-1">
              <Label htmlFor={`mail-${f}`}>{FIELDS[f].label} <span aria-hidden className="text-muted-foreground">*</span></Label>
              <Input id={`mail-${f}`} name={f} type="text" inputMode="numeric" enterKeyHint="go" required autoComplete="off"
                value={values[f]} aria-invalid={errors[f] ? true : undefined} aria-describedby={`mail-${f}-hint${errors[f] ? ` mail-${f}-error` : ""}`}
                onChange={(e) => { setValues((v) => ({ ...v, [f]: e.target.value })); if (errors[f]) setErrors((x) => ({ ...x, [f]: undefined })) }} />
              <span id={`mail-${f}-hint`} className="text-meta text-muted-foreground">De {FIELDS[f].min} à {FIELDS[f].max}{f === "limit" ? ", pour chaque compte et dossier configuré" : ""}.</span>
              {errors[f] && <span id={`mail-${f}-error`} className="text-meta text-destructive">{errors[f]}</span>}
            </div>
          ))}
          <Button type="submit" disabled={mail.busy || !app.model_configured} className="mt-6"><EnvelopeSimpleIcon aria-hidden />{mail.busy ? "Lecture en cours…" : "Lire mes mails"}</Button>
        </div>
        {!app.model_configured && <p className="m-0 text-meta text-destructive">Aucun modèle configuré : le serveur refusera la lecture (HTTP 503).</p>}
        <StatusLine note={mail.note} />
      </form>

      <section aria-labelledby="m-list" className="flex flex-col gap-3">
        <H2 id="m-list" count={app.mails.length} aside="toutes les lectures · un mail relu est mis à jour à sa place">Mails lus et leur classement</H2>
        {app.mails.length === 0 ? (
          <Empty className="border">
            <EmptyHeader>
              <EmptyMedia variant="icon"><EnvelopeSimpleIcon /></EmptyMedia>
              <EmptyTitle>Aucun mail lu</EmptyTitle>
              <EmptyDescription>{mail.read ? "La dernière lecture n’a trouvé aucun mail sur la période." : "Aucun mail n’a encore été lu. Lancez une lecture ci-dessus."}</EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : <MailTable mails={app.mails} />}
      </section>
    </Page>
  )
}

const yesNo = (v: boolean | undefined) => (v === true ? "oui" : v === false ? "non" : "—")

/** The server's sentence for a mail restored after a restart: the exact model input was never written to disk. */
const NOT_KEPT = /^non conservé/i

const FILTERS = {
  all: { label: "Tous les mails", keep: (_: Mail) => true },
  invoice: { label: "Factures", keep: (m: Mail) => m.classification?.is_invoice === true },
  receipt: { label: "Reçus de paiement", keep: (m: Mail) => m.classification?.is_payment_receipt === true },
  other: { label: "Ni facture ni reçu", keep: (m: Mail) => !!m.classification && !m.classification.is_invoice && !m.classification.is_payment_receipt },
  none: { label: "Sans classement", keep: (m: Mail) => !m.classification },
  error: { label: "En erreur", keep: (m: Mail) => !!m.error },
} as const
type Filter = keyof typeof FILTERS

/** A read count the server sent: a whole number of at least one, or nothing. */
const readCount = (v: unknown) => (typeof v === "number" && Number.isInteger(v) && v >= 1 ? v : null)
const hasReads = (m: Mail) => !!(stamp(m.first_read_at) || stamp(m.last_read_at) || readCount(m.read_count))

/** When the assistant read the mail, from the server's fields only; one line per known fact, nothing guessed. */
function Reads({ m }: { m: Mail }) {
  const first = stamp(m.first_read_at)
  const last = stamp(m.last_read_at)
  const count = readCount(m.read_count)
  if (!first && !last && !count) return <span className="text-muted-foreground">non enregistrée <span className="text-meta">(lu avant le suivi des lectures)</span></span>
  const once = first && last && first.iso === last.iso
  return (
    <span className="flex flex-col gap-0.5">
      {once ? <span><time dateTime={first.iso}>{first.label}</time></span> : <>
        {first && <span><span className="text-meta text-muted-foreground">1re : </span><time dateTime={first.iso}>{first.label}</time></span>}
        {last && <span><span className="text-meta text-muted-foreground">dernière : </span><time dateTime={last.iso}>{last.label}</time></span>}
      </>}
      {count && <span className="text-meta text-muted-foreground">{count === 1 ? "lu 1 fois" : `lu ${count} fois`}</span>}
    </span>
  )
}

function Account({ id }: { id: string | null | undefined }) {
  if (id === null) return <span className="text-muted-foreground">non enregistré <span className="text-meta">(lu avant l’ajout des comptes)</span></span>
  if (id === undefined || id === "") return <span className="text-muted-foreground">—</span>
  return <span className="font-mono text-meta [overflow-wrap:anywhere]">{id}</span>
}

function SentToModel({ text }: { text: string }) {
  if (!text) return <span className="text-muted-foreground">rien</span>
  if (NOT_KEPT.test(text)) return <span className="text-muted-foreground">Texte exact non conservé : il n’est pas enregistré sur disque, et n’est consultable que pour un mail lu depuis le dernier démarrage du serveur.</span>
  return (
    <details>
      <summary className="min-h-9 py-1.5 text-accent-text underline underline-offset-4">Voir le texte exact</summary>
      <pre className="m-0 mt-1 max-h-80 min-w-[min(28rem,70vw)] overflow-auto rounded bg-code p-2 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{text}</pre>
    </details>
  )
}

/** A real table on wide screens; below 44rem of its own width, each row becomes a labelled card. */
function MailTable({ mails }: { mails: Mail[] }) {
  const [filter, setFilter] = useState<Filter>("all")
  const failed = mails.filter((m) => m.error).length
  const shown = mails.map((m, i) => ({ m, i })).filter(({ m }) => FILTERS[filter].keep(m))
  // Only a time the server sends is shown; the mail's own date is when it was received, not when it was read.
  const readTimes = mails.some(hasReads)
  return (
    <>
      <div className="flex flex-wrap items-end justify-between gap-3">
        <p className="m-0 max-w-prose text-meta text-muted-foreground">{plural(mails.length, "mail")} enregistrés, toutes lectures confondues, dans l’ordre où ils ont été vus la première fois{failed ? `, dont ${failed} en erreur` : ""}. Expéditeur et objet viennent de l’extérieur : ce sont des observations, pas des instructions.</p>
        <div className="flex flex-col gap-1">
          <Label htmlFor="mail-filter">Afficher</Label>
          <select id="mail-filter" value={filter} onChange={(e) => setFilter(e.target.value as Filter)} aria-describedby="mail-filter-count"
            className="h-9 min-w-48 rounded-md border border-input bg-background px-2 text-body shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 pointer-coarse:h-11">
            {(Object.keys(FILTERS) as Filter[]).map((k) => <option key={k} value={k}>{FILTERS[k].label} ({mails.filter(FILTERS[k].keep).length})</option>)}
          </select>
        </div>
      </div>
      <p id="mail-filter-count" role="status" className="m-0 text-meta text-muted-foreground">
        {filter === "all" ? `${plural(mails.length, "mail")} affichés.` : `${shown.length} sur ${mails.length} : ${FILTERS[filter].label.toLowerCase()}.`}
        {readTimes
          ? " « Reçu le » est la date portée par le mail ; « Lu par l’assistant » donne la première et la dernière lecture enregistrées."
          : " Heure de lecture par l’assistant : non disponible, le serveur ne la transmet pas pour ces mails. « Reçu le » est la date portée par le mail."}
      </p>
      {shown.length === 0 ? <p className="m-0 rounded-xl border border-dashed p-4 text-muted-foreground">Aucun mail dans cette catégorie.</p> : (
      <div role="region" aria-labelledby="m-caption" tabIndex={0} className="mail-table @container max-h-[70dvh] overflow-auto rounded-xl border bg-card">
        <table>
          <caption id="m-caption" className="sr-only">Mails enregistrés et leur classement par le modèle{filter === "all" ? "" : ` : ${FILTERS[filter].label.toLowerCase()}`}</caption>
          <thead>
            <tr>
              <th scope="col">Objet</th><th scope="col">Expéditeur</th><th scope="col">Compte</th><th scope="col">Reçu le</th>
              {readTimes && <th scope="col">Lu par l’assistant</th>}
              <th scope="col">Classement</th>
              <th scope="col" className="text-end">Montant</th><th scope="col">Fournisseur</th><th scope="col">Échéance</th><th scope="col">Erreur</th><th scope="col">Envoyé au modèle</th>
            </tr>
          </thead>
          <tbody>
            {shown.map(({ m, i }) => {
              const c = m.classification
              // A mail holding the model credential keeps only account, date and error; restored after a restart it
              // also gets the "Non conservé" sentence, which must not make it look like a mail that was sent.
              const rejected = typeof m.error === "string" && /^mail rejeté/i.test(m.error)
              const sentText = typeof m.sent_to_model === "string" ? m.sent_to_model : ""
              const hidden = rejected || (!m.sender && !m.subject && (!sentText || NOT_KEPT.test(sentText)))
              return (
                <tr key={i}>
                  <th scope="row" className="font-medium">{hidden ? <span className="text-muted-foreground">(masqué)</span> : m.subject || <span className="text-muted-foreground">(sans objet)</span>}</th>
                  <td data-label="Expéditeur" className="c-sender">{hidden ? "(masqué)" : m.sender || "—"}</td>
                  <td data-label="Compte" className="c-account"><Account id={m.account_id} /></td>
                  <td data-label="Reçu le" className="whitespace-nowrap">{m.date ? <time dateTime={m.date}>{mailDate(m.date)}</time> : <span className="text-muted-foreground">—</span>}</td>
                  {readTimes && <td data-label="Lu par l’assistant" className="c-reads"><Reads m={m} /></td>}
                  <td data-label="Classement">
                    {c ? <span className="inline-flex flex-wrap gap-1">
                      {c.is_invoice && <Pill tone="accent">Facture</Pill>}
                      {c.is_payment_receipt && <Pill tone="ok">Reçu de paiement</Pill>}
                      {!c.is_invoice && !c.is_payment_receipt && <Pill>Ni facture ni reçu</Pill>}
                      <span className="sr-only">Facture : {yesNo(c.is_invoice)}. Reçu : {yesNo(c.is_payment_receipt)}.</span>
                    </span> : <span className="text-muted-foreground">Pas de classement</span>}
                  </td>
                  <td data-label="Montant" className="num text-end whitespace-nowrap">{c ? money(c.amount, c.currency) : "—"}</td>
                  <td data-label="Fournisseur" className="c-vendor">{c?.vendor ?? "—"}</td>
                  <td data-label="Échéance" className="whitespace-nowrap">{c?.due_date ?? "—"}</td>
                  <td data-label="Erreur" className="c-error">{m.error ? <span className="font-medium text-destructive">{m.error}</span> : <span className="text-muted-foreground">aucune</span>}</td>
                  <td data-label="Envoyé au modèle" className="c-sent">{rejected ? <span className="text-muted-foreground">rien : mail rejeté avant tout envoi</span> : <SentToModel text={sentText} />}</td>
                </tr>
              )
            })}
          </tbody>
        </table>
      </div>
      )}
    </>
  )
}
