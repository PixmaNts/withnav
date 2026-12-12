import { ReceiptIcon } from "@phosphor-icons/react"
import type { EngineTaskDetail } from "./api"
import { manualWait } from "./task-words"

const INVOICE_SOURCE = "facture reçue par mail"
const REVIEW_SOURCE = "reçu de paiement à vérifier"
const euros = new Intl.NumberFormat("fr-FR", { style: "currency", currency: "EUR" })
const calendarDate = new Intl.DateTimeFormat("fr-FR", { dateStyle: "long", timeZone: "UTC" })

type Receipt =
  | { kind: "waiting"; reference: string; issuer: string; amount: number }
  | { kind: "matched"; reference: string; paidOn: string; date: Date }
  | { kind: "review"; reference: string; reason: "no_exact_match" | "ambiguous_match" }

const record = (value: unknown) => value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : null
const text = (value: unknown): value is string => typeof value === "string" && value.trim() !== ""
const hasMailEvidence = (task: EngineTaskDetail) => task.evidence.some((entry) => entry.startsWith("mail:") && text(entry.slice(5)))

/** The mail workflows have no receipt type on the wire. Check their provenance and payloads,
 * not the task title or arbitrary workflow data. */
export function taskReceipt(task: EngineTaskDetail): Receipt | null {
  if (task.kind !== "task" || task.creator.kind !== "workflow" || task.provenance !== "external" || manualWait(task)) return null

  if (task.source_label === INVOICE_SOURCE && task.state === "waiting" && task.assignee.kind === "owner" && hasMailEvidence(task)) {
    const wait = record(task.waiting_for)
    if (wait && Object.keys(wait).length === 3 && text(wait.receipt_reference) && text(wait.issuer)
      && typeof wait.amount_cents === "string" && /^[1-9]\d*$/.test(wait.amount_cents)) {
      const cents = Number(wait.amount_cents)
      if (cents <= 100_000_000) return { kind: "waiting", reference: wait.receipt_reference, issuer: wait.issuer, amount: cents / 100 }
    }
  }

  if (task.source_label === INVOICE_SOURCE && task.state === "done") {
    const receipt = record(record(task.result)?.receipt)
    if (receipt && text(receipt.reference) && text(receipt.message_ref) && task.evidence.includes(`mail:${receipt.message_ref}`)
      && typeof receipt.paid_on === "string" && /^\d{4}-\d{2}-\d{2}$/.test(receipt.paid_on)) {
      // The receipt reports a calendar day, not an instant. Parse and display in UTC to keep that day in every browser zone.
      const date = new Date(receipt.paid_on)
      if (Number.isFinite(date.getTime()) && date.toISOString().slice(0, 10) === receipt.paid_on)
        return { kind: "matched", reference: receipt.reference, paidOn: receipt.paid_on, date }
    }
  }

  // A workflow that merely subscribes to receipts gets the same source label, but no receipt evidence.
  if (task.source_label === REVIEW_SOURCE && task.assignee.kind === "owner" && hasMailEvidence(task)) {
    const review = record(task.data)
    if (review && text(review.reference) && (review.reason === "no_exact_match" || review.reason === "ambiguous_match"))
      return { kind: "review", reference: review.reference, reason: review.reason }
  }

  return null
}

export function TaskReceipt({ receipt }: { receipt: Receipt }) {
  const status = receipt.kind === "waiting" ? "En attente du reçu"
    : receipt.kind === "matched" ? "Reçu rapproché de la facture" : "Reçu à vérifier"
  return (
    <section data-section="task-receipt" data-receipt-state={receipt.kind} className="flex min-w-0 flex-col gap-2.5 rounded-xl border bg-card px-4 py-3">
      <header className="flex items-start gap-2.5">
        <span className="grid size-8 shrink-0 place-items-center rounded-md bg-muted text-muted-foreground"><ReceiptIcon aria-hidden className="size-4" /></span>
        <div className="flex min-w-0 flex-col">
          <p className="m-0 text-meta text-muted-foreground">Reçu de paiement</p>
          <h2 className="m-0 font-medium">{status}</h2>
        </div>
      </header>
      <dl className="m-0 flex flex-wrap gap-x-5 gap-y-2 border-t pt-2.5 text-sm [overflow-wrap:anywhere]">
        <div className="min-w-0"><dt className="text-meta text-muted-foreground">Référence de facture</dt><dd className="m-0 font-medium">{receipt.reference}</dd></div>
        {receipt.kind === "waiting" && <>
          <div className="min-w-0"><dt className="text-meta text-muted-foreground">Émetteur</dt><dd className="m-0">{receipt.issuer}</dd></div>
          <div><dt className="text-meta text-muted-foreground">Montant attendu</dt><dd className="m-0 tabular-nums">{euros.format(receipt.amount)}</dd></div>
        </>}
        {receipt.kind === "matched" && <div><dt className="text-meta text-muted-foreground">Date indiquée sur le reçu</dt><dd className="m-0"><time dateTime={receipt.paidOn}>{calendarDate.format(receipt.date)}</time></dd></div>}
      </dl>
      {receipt.kind === "matched" && <p className="m-0 text-meta text-muted-foreground">Le rapprochement ne confirme pas le règlement auprès de la banque.</p>}
      {receipt.kind === "review" && <p className="m-0 text-sm" data-receipt-reason={receipt.reason}>
        {receipt.reason === "no_exact_match" ? "Aucune facture en attente ne correspond exactement au reçu."
          : "Plusieurs factures en attente peuvent correspondre au reçu."} Aucune facture n’a été clôturée automatiquement.
      </p>}
    </section>
  )
}
