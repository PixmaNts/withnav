import type { Envelope, SessionView } from "@withnav/chat"

type Unsent = { id: string; name: string; reason: string }
/** The images one answer was given without, as its `llm.response` names them, or a resume of the conversation. */
export type UnsentReport = { seq: number; resumed: true } | { seq: number; resumed?: undefined; turn: string; task: string | null; images: Unsent[] }

/** The images `envelope` says its model was not shown, or the resume it announces; null for any other event. */
export function unsentIn(envelope: Envelope): UnsentReport | null {
  const p = envelope.payload
  // Every resume, after a stop or a crash, turns bypass off in the history: it announces itself no other way.
  if (envelope.kind === "session.bypass" && p?.by === "system:resume") return { seq: envelope.seq, resumed: true }
  if (envelope.kind !== "llm.response" || !Array.isArray(p?.images_not_sent)) return null
  const images = (p.images_not_sent as Record<string, unknown>[])
    .filter((i) => typeof i?.attachment_id === "string")
    .map((i) => ({ id: String(i.attachment_id), name: typeof i.name === "string" ? i.name : "", reason: String(i.reason) }))
  return images.length ? { seq: envelope.seq, turn: String(p.turn_id), task: envelope.correlation_id ?? null, images } : null
}

function sentence(reason: string, images: Unsent[]): string {
  const names = images.map((i) => (i.name ? `« ${i.name} »` : "une image sans nom"))
  const what = names.length > 1 ? `${names.slice(0, -1).join(", ")} et ${names[names.length - 1]}` : names[0]
  const it = images.length > 1 ? "les" : "la"
  const missed = `Le modèle n’a pas vu ${what} : `
  const tick = `S’il les lit, cochez « Images » pour lui dans Administration › Modèles : Bosco essaiera de ${it} lui envoyer à votre prochain message. Sinon, choisissez un modèle qui les lit.`
  switch (reason) {
    case "model_cannot_see":
      return `${missed}d’après ses réglages, il ne lit pas les images. ${tick}`
    case "support_unknown":
      return `${missed}ses réglages ne disent pas s’il lit les images. ${tick}`
    case "request_limit":
      return `${missed}cette conversation porte trop d’images, et les plus récentes passent d’abord. Joignez de nouveau celles dont il a besoin.`
    default:
      return `${missed}Bosco n’a pas pu ${it} relire. Joignez-${it} de nouveau.`
  }
}

/**
 * `view` with a line after each answer given without some pictures. The host names a picture again when its model was
 * shown it meanwhile, and the owner reads it again; also after a resume of the conversation, where the owner does not.
 */
export function withUnsentImages(view: SessionView, reports: UnsentReport[]): SessionView {
  // An event is announced a frame before the view holds its turn.
  const known = reports.filter((r) => view.lastSeq !== null && r.seq <= view.lastSeq)
  if (known.length === 0) return view
  // What was said since the last resume, and before it.
  let said = new Set<string>()
  const before = new Set<string>()
  const items = [...view.items]
  for (const report of known) {
    if (report.resumed) {
      for (const name of said) before.add(name)
      said = new Set()
      continue
    }
    const name = (i: Unsent) => `${i.reason}:${i.id}`
    const news = report.images.filter((i) => said.has(name(i)) || !before.has(name(i)))
    for (const i of report.images) said.add(name(i))
    const lines = [...new Set(news.map((i) => i.reason))].map((reason) => ({
      kind: "notice" as const, key: `images:${report.seq}:${reason}`, tone: "info" as const, text: sentence(reason, news.filter((i) => i.reason === reason)),
    }))
    // A turn resumed after an authorisation keeps its key and its task, and takes a new id.
    const last = (of: (turn: Extract<SessionView["items"][number], { kind: "turn" }>) => boolean) => items.findLastIndex((i) => i.kind === "turn" && of(i))
    let at = last((t) => t.turnId === report.turn || t.key === `turn:${report.turn}`)
    if (at < 0 && report.task) at = last((t) => t.taskId === report.task)
    if (at < 0) at = items.length - 1
    while (items[at + 1]?.key.startsWith("images:")) at += 1
    items.splice(at + 1, 0, ...lines)
  }
  return { ...view, items }
}
