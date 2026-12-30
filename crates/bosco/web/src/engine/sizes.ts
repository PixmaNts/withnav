/** Bytes as decimal megabytes, « 2,6 Mo ». Each screen chooses its own smaller and larger units. */
export const megabytesFr = (bytes: number) => `${(bytes / 1_000_000).toLocaleString("fr-FR", { maximumFractionDigits: 1 })} Mo`
