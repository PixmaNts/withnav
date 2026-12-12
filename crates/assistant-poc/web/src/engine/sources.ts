import { useEffect, useState } from "react"

/**
 * The shell's sources summary (design v4: « 1 source couldn’t check »), from the one source the host reports:
 * the inbound mail intake, `GET /api/v1/mail/intake` (Owner). Only its health and times are read, never a count or
 * an error shown as mail content. A host without the route (404) or a bearer (403) shows no summary; an intake not
 * configured says so rather than claiming a check.
 */
export type SourceTone = "ok" | "bad" | "idle"
export type SourceStatus = { name: string; short: string; tone: SourceTone; detail: string }

const timeFr = (iso: unknown) => {
  if (typeof iso !== "string") return null
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? null : d.toLocaleTimeString("fr-FR", { timeZone: "Europe/Paris", hour: "2-digit", minute: "2-digit" })
}

/** The intake's answer in words; null when it says nothing this page knows. */
export function intakeStatus(body: unknown): SourceStatus | null {
  if (!body || typeof body !== "object") return null
  const b = body as Record<string, unknown>
  const name = "Courrier entrant"
  if (b.configured === false) return { name, short: "non configuré", tone: "idle", detail: "Aucune relève de courrier n’est configurée sur cet assistant." }
  if (b.configured !== true) return null
  const failures = typeof b.consecutive_failures === "number" ? b.consecutive_failures : 0
  const lastOk = timeFr(b.last_success_at)
  if (b.health === "checked") return { name, short: lastOk ? `relevé à ${lastOk}` : "relevé", tone: "ok", detail: `Dernière relève réussie${lastOk ? ` à ${lastOk}` : ""}.` }
  if (b.health === "could_not_check") {
    const why = typeof b.last_error === "string" ? ` ${b.last_error}` : ""
    return { name, short: "relève impossible", tone: "bad", detail: `${failures > 1 ? `${failures} essais de suite ont échoué` : "La dernière relève a échoué"}${lastOk ? ` ; dernière réussie à ${lastOk}` : ""}.${why}` }
  }
  if (b.health === "not_polled_yet") return { name, short: "pas encore relevé", tone: "idle", detail: "Configuré, pas encore relevé depuis le démarrage." }
  return null
}

/** The summary in one line: « 1 source n’a pas pu être relevée », « Courrier relevé à 09:12 »… */
export function summaryFr(s: SourceStatus): string {
  if (s.tone === "bad") return "1 source n’a pas pu être relevée"
  return `${s.name} : ${s.short}`
}

export const SOURCES_POLL_MS = 60_000

/** Reads the intake now, then every minute and on `refresh`; null while unknown or not offered to this browser. */
export function useSources(refresh: number, onSignedOut: () => void): SourceStatus[] | null {
  const [sources, setSources] = useState<SourceStatus[] | null>(null)
  useEffect(() => {
    let live = true
    const read = async () => {
      try {
        const r = await fetch("/api/v1/mail/intake", { credentials: "same-origin" })
        if (r.status === 401) { onSignedOut(); return }
        if (!r.ok) { if (live && (r.status === 403 || r.status === 404)) setSources(null); return }
        const s = intakeStatus(await r.json().catch(() => null))
        if (live) setSources(s ? [s] : null)
      } catch { /* unreachable: the last summary stays */ }
    }
    void read()
    const timer = setInterval(() => void read(), SOURCES_POLL_MS)
    return () => { live = false; clearInterval(timer) }
  }, [refresh, onSignedOut])
  return sources
}
