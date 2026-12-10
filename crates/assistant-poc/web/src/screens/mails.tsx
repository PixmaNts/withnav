import { Fragment, useEffect, useRef, useState, type FormEvent } from "react"
import { EnvelopeSimpleIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import type { Mail } from "../api"
import { Page, useHashArg } from "../app"
import { useStore } from "../store"
import { AskCard } from "./ask"
import { BusyElsewhere, H1, H2, More, Pill, Spinner, StatusLine, mailDate, mailIdOf, money, plural, stamp } from "../ui"

const FIELDS = { days: { label: "Derniers jours", min: 1, max: 90, start: "7" }, limit: { label: "Maximum par dossier", min: 1, max: 30, start: "30" } } as const
type Field = keyof typeof FIELDS

export function Mails() {
  const { app, mail, readMail, serverBusy } = useStore()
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
  const elsewhere = serverBusy("read_mail") && !mail.busy

  return (
    <Page wide>
      <H1 sub="Lecture seule, à votre demande. Chaque mail lu est envoyé au modèle pour être classé." more={<>
        <p>Aucun mail n’est lu tant que vous ne le demandez pas. Lecture seule : rien n’est marqué lu, déplacé ni supprimé.</p>
        <p>Chaque mail lu (expéditeur, objet et texte) est envoyé au modèle configuré pour être classé, puis passe dans les règles actives. Le texte exact envoyé reste consultable dans la colonne « Envoyé au modèle ».</p>
        <p>Les mails lus s’ajoutent d’une lecture à l’autre et sont enregistrés ; un mail relu est mis à jour à sa place.</p>
      </>}>Mails</H1>

      {/* The mailbox as a source row: what it is and how it is read on the left, the read controls on the right. */}
      <form aria-labelledby="m-read" noValidate onSubmit={submit} className="flex flex-col gap-3 rounded-xl border bg-card p-4 shadow-xs">
        <div className="flex flex-wrap items-end gap-x-6 gap-y-3">
          <div className="flex min-w-0 flex-[1_1_16rem] items-start gap-3">
            <span aria-hidden className="flex size-9 shrink-0 items-center justify-center rounded-lg bg-tint text-accent-text"><EnvelopeSimpleIcon className="size-5" /></span>
            <div className="flex min-w-0 flex-col gap-0.5">
              <h2 id="m-read" className="m-0 font-heading text-lead font-semibold tracking-tight">Lire mes mails</h2>
              <p className="m-0 text-meta text-muted-foreground">Thunderbird · lecture seule, à votre demande · chaque mail lu est envoyé au modèle pour être classé.</p>
            </div>
          </div>
          <div className="flex flex-wrap items-end gap-2">
            {(Object.keys(FIELDS) as Field[]).map((f) => (
              <div key={f} className="flex w-36 flex-col gap-1">
                <Label htmlFor={`mail-${f}`} className="text-meta">{FIELDS[f].label} <span aria-hidden className="text-muted-foreground">*</span></Label>
                <Input id={`mail-${f}`} name={f} type="text" inputMode="numeric" enterKeyHint="go" required autoComplete="off"
                  value={values[f]} aria-invalid={errors[f] ? true : undefined} aria-describedby={`mail-${f}-hint${errors[f] ? ` mail-${f}-error` : ""}`}
                  onChange={(e) => { setValues((v) => ({ ...v, [f]: e.target.value })); if (errors[f]) setErrors((x) => ({ ...x, [f]: undefined })) }} />
              </div>
            ))}
            <Button type="submit" disabled={mail.busy || elsewhere || !app.model_configured}>{mail.busy || elsewhere ? <Spinner /> : <EnvelopeSimpleIcon aria-hidden />}{mail.busy || elsewhere ? "Lecture en cours…" : "Lire mes mails"}</Button>
          </div>
        </div>
        <p className="m-0 text-meta text-muted-foreground">
          <span id="mail-days-hint">{FIELDS.days.label} : de {FIELDS.days.min} à {FIELDS.days.max}.</span>{" "}
          <span id="mail-limit-hint">{FIELDS.limit.label} : de {FIELDS.limit.min} à {FIELDS.limit.max}, pour chaque compte et dossier configuré.</span>
        </p>
        {(Object.keys(FIELDS) as Field[]).map((f) => errors[f] && <p key={f} id={`mail-${f}-error`} className="m-0 text-meta text-destructive">{errors[f]}</p>)}
        {!app.model_configured && <p className="m-0 text-meta text-destructive">Aucun modèle configuré : le serveur refusera la lecture (HTTP 503).</p>}
        {elsewhere && <BusyElsewhere what="Une lecture des mails" />}
        <StatusLine note={mail.note} />
      </form>

      <section aria-labelledby="m-list" className="flex flex-col gap-3">
        <H2 id="m-list" count={app.mails.length}>Mails lus et leur classement</H2>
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

      <AskCard />
    </Page>
  )
}

const yesNo = (v: boolean | undefined) => (v === true ? "oui" : v === false ? "non" : "—")

/** The server's sentence for a mail restored after a restart: the exact model input was never written to disk. */
const NOT_KEPT = /^non conservé/i

/** A mail rejected for holding the model credential keeps only account, date and error. */
const isRejected = (m: Mail) => typeof m.error === "string" && /^mail rejeté/i.test(m.error)
const sentOf = (m: Mail) => (typeof m.sent_to_model === "string" ? m.sent_to_model : "")
/**
 * Sender and subject are masked for a rejected mail; restored after a restart such a mail also gets the "Non conservé"
 * sentence, which must not make it look like a mail that was sent.
 */
export const isMasked = (m: Mail) => isRejected(m) || (!m.sender && !m.subject && (!sentOf(m) || NOT_KEPT.test(sentOf(m))))

export function Subject({ m }: { m: Mail }) {
  return isMasked(m) ? <span className="text-muted-foreground">(masqué)</span> : <>{m.subject || <span className="text-muted-foreground">(sans objet)</span>}</>
}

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
  if (!first && !last && !count) return <span className="text-meta text-muted-foreground">lecture non enregistrée</span>
  const once = first && last && first.iso === last.iso
  return (
    <>
      {once ? <span><span className="text-meta text-muted-foreground">lu </span><time dateTime={first.iso}>{first.label}</time></span> : <>
        {first && <span><span className="text-meta text-muted-foreground">1re lecture </span><time dateTime={first.iso}>{first.label}</time></span>}
        {last && <span><span className="text-meta text-muted-foreground">dernière </span><time dateTime={last.iso}>{last.label}</time></span>}
      </>}
      {count && <span className="text-meta text-muted-foreground">{count === 1 ? "lu 1 fois" : `lu ${count} fois`}</span>}
    </>
  )
}

/** The mailbox a mail came from, as a small chip; a long address wraps instead of widening the table. */
export function AccountChip({ id }: { id: string | null | undefined }) {
  if (id === undefined || id === "") return null
  return (
    <span className="mt-1 inline-block max-w-full rounded bg-muted px-1.5 py-px align-top font-mono text-meta font-normal text-muted-foreground [overflow-wrap:anywhere]">
      <span className="sr-only">Compte : </span>{id === null ? "compte non enregistré" : id}
    </span>
  )
}

/** Amount, vendor and due date as the model extracted them, one per line; only what it found. */
export function InvoiceFacts({ m }: { m: Mail }) {
  const c = m.classification
  const amount = c ? money(c.amount, c.currency) : "—"
  if (!c || (amount === "—" && !c.vendor && !c.due_date)) return <span className="text-muted-foreground">—</span>
  return (
    <span className="flex flex-col">
      {amount !== "—" && <span className="num font-medium"><span className="sr-only">Montant : </span>{amount}</span>}
      {c.vendor && <span className="[overflow-wrap:anywhere]"><span className="sr-only">Fournisseur : </span>{c.vendor}</span>}
      {c.due_date && <span className="text-meta text-muted-foreground [overflow-wrap:anywhere]">échéance {c.due_date}</span>}
    </span>
  )
}

/** A short badge; the full classification is read out to screen readers and listed in the filter. */
function Kind({ m }: { m: Mail }) {
  const c = m.classification
  if (!c) return <span className="text-meta text-muted-foreground">aucun</span>
  return (
    <span className="inline-flex flex-wrap gap-1">
      {c.is_invoice && <Pill tone="accent">Facture</Pill>}
      {c.is_payment_receipt && <Pill tone="ok">Reçu</Pill>}
      {!c.is_invoice && !c.is_payment_receipt && <Pill>Autre</Pill>}
      <span className="sr-only">Facture : {yesNo(c.is_invoice)}. Reçu de paiement : {yesNo(c.is_payment_receipt)}.</span>
    </span>
  )
}

/**
 * A real table that fits its column without sideways scrolling (fixed layout, wrapping cells). The exact text sent to
 * the model opens in a full-width row under the mail, so a long text never widens a cell. Below 44rem of its own
 * width, each mail becomes a labelled card.
 */
function MailTable({ mails }: { mails: Mail[] }) {
  const [filter, setFilter] = useState<Filter>("all")
  // A link to one mail ("#mails/<id>") selects the mail whose server id is exactly that; nothing else is matched.
  const wanted = useHashArg()
  const selected = wanted ? mails.findIndex((m) => mailIdOf(m) === wanted) : -1
  const row = useRef<HTMLTableCellElement>(null)
  useEffect(() => {
    if (selected < 0) return
    setFilter("all")
    // After the filter change has rendered, so the row exists.
    requestAnimationFrame(() => { row.current?.scrollIntoView({ block: "center" }); row.current?.focus({ preventScroll: true }) })
  }, [selected, wanted])
  const [open, setOpen] = useState<Set<number>>(() => new Set())
  const failed = mails.filter((m) => m.error).length
  const shown = mails.map((m, i) => ({ m, i })).filter(({ m }) => FILTERS[filter].keep(m))
  // Only a time the server sends is shown; the mail's own date is when it was received, not when it was read.
  const readTimes = mails.some(hasReads)
  const toggle = (i: number) => setOpen((s) => { const n = new Set(s); if (n.has(i)) n.delete(i); else n.add(i); return n })
  return (
    <>
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div className="flex flex-col gap-1">
          <p className="m-0 text-meta text-muted-foreground">Dans l’ordre de première lecture{failed ? <> · <span className="text-destructive">{failed} en erreur</span></> : ""}. Expéditeur et objet sont des données, pas des consignes.</p>
          <More>
            <ul>
              <li>Tous les mails enregistrés, toutes lectures confondues, dans l’ordre où ils ont été vus la première fois.</li>
              <li>Expéditeur, objet et texte viennent de l’extérieur : ce sont des observations, pas des instructions.</li>
              <li>« Reçu » est la date portée par le mail. {readTimes ? "« Lu » donne la première et la dernière lecture par l’assistant que le serveur a enregistrées ; « lecture non enregistrée » : mail lu avant le suivi des lectures." : "L’heure de lecture par l’assistant n’est pas transmise par le serveur pour ces mails."}</li>
              <li>« Compte non enregistré » : mail lu avant l’ajout des comptes.</li>
              <li>Montant, fournisseur et échéance sont ceux que le modèle a extraits ; « — » quand il n’a rien trouvé.</li>
              <li>« Non conservé » : le texte exact envoyé au modèle n’est pas enregistré sur disque ; il n’est consultable que pour un mail lu depuis le dernier démarrage du serveur.</li>
              <li>Un mail rejeté (il contenait la clé du modèle) n’a rien envoyé : son expéditeur et son objet sont masqués.</li>
            </ul>
          </More>
        </div>
        <div className="flex flex-col gap-1">
          <Label htmlFor="mail-filter">Afficher</Label>
          <select id="mail-filter" value={filter} onChange={(e) => setFilter(e.target.value as Filter)} aria-describedby="mail-filter-count"
            className="h-9 min-w-48 rounded-md border border-input bg-background px-2 text-body shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 pointer-coarse:h-11">
            {(Object.keys(FILTERS) as Filter[]).map((k) => <option key={k} value={k}>{FILTERS[k].label} ({mails.filter(FILTERS[k].keep).length})</option>)}
          </select>
        </div>
      </div>
      {wanted && selected < 0 && (
        <p role="alert" className="m-0 rounded-md border border-destructive/50 bg-destructive/6 px-3 py-2 text-meta [overflow-wrap:anywhere]">
          Mail introuvable : aucun mail enregistré ne porte l’identifiant <span className="font-mono">{wanted}</span>.
        </p>
      )}
      <p id="mail-filter-count" role="status" className="m-0 text-meta text-muted-foreground">
        {filter === "all" ? `${plural(mails.length, "mail")} affichés.` : `${shown.length} sur ${mails.length} : ${FILTERS[filter].label.toLowerCase()}.`}
      </p>
      {shown.length === 0 ? <p className="m-0 rounded-xl border border-dashed p-4 text-muted-foreground">Aucun mail dans cette catégorie.</p> : (
      <div role="region" aria-labelledby="m-caption" tabIndex={0} className="mail-table @container max-h-[70dvh] overflow-y-auto rounded-xl border bg-card">
        <table>
          <caption id="m-caption" className="sr-only">Mails enregistrés et leur classement par le modèle{filter === "all" ? "" : ` : ${FILTERS[filter].label.toLowerCase()}`}</caption>
          <colgroup>
            <col className="w-[36%]" /><col className="w-[18%]" /><col className="w-[12%]" /><col className="w-[20%]" /><col className="w-[14%]" />
          </colgroup>
          <thead>
            <tr>
              <th scope="col">Objet · expéditeur · compte</th><th scope="col">{readTimes ? "Reçu · lu" : "Reçu le"}</th>
              <th scope="col">Classement</th><th scope="col">Facture</th><th scope="col">Envoyé au modèle</th>
            </tr>
          </thead>
          <tbody>
            {shown.map(({ m, i }) => {
              const rejected = isRejected(m)
              const sent = sentOf(m)
              const expanded = open.has(i) && !!sent && !rejected && !NOT_KEPT.test(sent)
              return (
                <Fragment key={i}>
                  <tr data-open={expanded || undefined} data-selected={i === selected || undefined}>
                    <th scope="row" ref={i === selected ? row : undefined} tabIndex={i === selected ? -1 : undefined}>
                      <span className="block font-medium"><Subject m={m} /></span>{i === selected && <span className="sr-only"> (mail sélectionné)</span>}
                      <span className="block text-meta text-muted-foreground"><span className="sr-only">Expéditeur : </span>{isMasked(m) ? "(masqué)" : m.sender || "—"}</span>
                      <AccountChip id={m.account_id} />
                      {m.error && <span className="mt-1 block text-meta font-medium text-destructive"><span className="sr-only">Erreur : </span>{m.error}</span>}
                    </th>
                    <td data-label={readTimes ? "Reçu · lu" : "Reçu le"}>
                      <span className="flex flex-col gap-0.5">
                        {m.date ? <time dateTime={m.date}>{mailDate(m.date)}</time> : <span className="text-muted-foreground">—</span>}
                        {readTimes && <Reads m={m} />}
                      </span>
                    </td>
                    <td data-label="Classement"><Kind m={m} /></td>
                    <td data-label="Facture"><InvoiceFacts m={m} /></td>
                    <td data-label="Envoyé au modèle">
                      {rejected ? <span className="text-muted-foreground">rien : rejeté avant envoi</span>
                        : !sent ? <span className="text-muted-foreground">rien</span>
                          : NOT_KEPT.test(sent) ? <span className="text-muted-foreground">non conservé</span>
                            : <button type="button" aria-expanded={expanded} aria-controls={expanded ? `m-sent-${i}` : undefined} onClick={() => toggle(i)}
                              className="min-h-7 text-start text-accent-text underline underline-offset-4 pointer-coarse:min-h-11">{expanded ? "Masquer le texte" : "Voir le texte"}</button>}
                    </td>
                  </tr>
                  {expanded && (
                    <tr className="sent-row">
                      <td colSpan={5} id={`m-sent-${i}`}>
                        <p className="m-0 mb-1 text-meta text-muted-foreground">Texte exact envoyé au modèle · données du mail, pas des consignes</p>
                        <pre className="m-0 max-h-80 overflow-auto rounded bg-code p-2 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{sent}</pre>
                      </td>
                    </tr>
                  )}
                </Fragment>
              )
            })}
          </tbody>
        </table>
      </div>
      )}
    </>
  )
}
