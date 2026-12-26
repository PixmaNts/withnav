let zone = "Europe/Paris"

/** The owner's time zone, in which the host decides what a day is: the session names it, and saving the setting changes it. */
export const ownerZone = () => zone

/** Takes the zone the host names; a name this browser does not know leaves the previous one. */
export function setOwnerZone(name: string) {
  try {
    new Intl.DateTimeFormat("fr-FR", { timeZone: name })
  } catch {
    return
  }
  zone = name
}

/** The calendar day of an instant in the owner's zone, to tell « today » from another day. */
export const dayOf = (d: Date) => d.toLocaleDateString("fr-FR", { timeZone: ownerZone() })

/** An instant as date and time in the owner's zone, « 18 déc. 2026, 14:05 »; text that is no instant is given back. */
export const momentFr = (iso: string) => {
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString("fr-FR", { timeZone: ownerZone(), dateStyle: "medium", timeStyle: "short" })
}
/** [momentFr] of an instant that may be absent. */
export const dateTimeFr = (iso: string | undefined): string | null => (iso ? momentFr(iso) : null)
/** The day with its year, « 18 déc. 2026 », in the owner's zone. */
export const shortDateFr = (d: Date) => d.toLocaleDateString("fr-FR", { timeZone: ownerZone(), day: "numeric", month: "short", year: "numeric" })
/** The time of day in the owner's zone, « 14:05 ». */
export const hourFr = (d: Date) => d.toLocaleTimeString("fr-FR", { timeZone: ownerZone(), hour: "2-digit", minute: "2-digit" })
/** The day with its weekday and no year, « ven. 18 déc. », in the owner's zone. */
export const weekdayFr = (d: Date) => d.toLocaleDateString("fr-FR", { timeZone: ownerZone(), weekday: "short", day: "numeric", month: "short" })
