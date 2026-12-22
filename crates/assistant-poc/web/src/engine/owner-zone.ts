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
