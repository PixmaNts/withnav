// The development data switch: the same derived values fed worst-case or empty data, so every
// screen can be checked for overflow, clipped actions and empty boxes (ASSISTANT.md, Worst case).

/** Plausible real values: a French household, long official names, unbreakable file names. */
export const WORST: [string, string][] = [
  ["Facture accueil périscolaire — novembre 2026", "Facture des activités périscolaires et de restauration scolaire — Groupe scolaire Jean-Jaurès élémentaire — novembre 2026"],
  ["facture-FAC-2611-0412.pdf", "Facture_Periscolaire_Novembre_2026_FAC-2026-11-PERI-000412_JEAN-JAURES_ELEMENTAIRE_definitif(1).pdf"],
  ["regie-periscolaire@montreuil.example", "ne-pas-repondre.regie-periscolaire-restauration@services-numeriques.montreuil.example"],
  ["Régie périscolaire, Ville de Montreuil", "Régie municipale des activités périscolaires, de la restauration scolaire et des centres de loisirs, Ville de Montreuil"],
  ["After-school care · November", "After-school care and canteen, Jean-Jaurès elementary · November 2026"],
  ["after-school care · November", "after-school care and canteen, Jean-Jaurès elementary · November 2026"],
  ["FAC-2611-0412", "FAC-2026-11-PERI-000412-JJ-ELEM"],
  ["€148.60", "€1,148.60"],
  ["Léa’s swimming club renewal", "Léa-Mathilde’s registration renewal, AS Montreuil Natation, Dauphins 2 group"],
  ["Sign Léa’s swimming club form", "Sign Léa-Mathilde’s registration renewal for AS Montreuil Natation"],
  ["Kestrel 20 kids’ bike for Léo", "Kestrel 20″ Junior Trail 7-speed hydraulic-disc bike for Léonard-Aurélien"],
  ["Kestrel 20", "Kestrel 20″ Junior Trail 7-speed"],
  ["Cycles Martin", "Cycles Martin & Fils, Atelier Vélo Croix-de-Chavaux"],
  ["Assurmut", "Mutuelle d’Assurance des Instituteurs et Professeurs de France"],
  ["/data/.sync.lock", "/volume1/docker/immich-photo-backup/library/.immich-sync-in-progress.lock"],
  ["Family mailbox", "famille.wisniewska-oberhauser@messagerie-familiale.example"],
  ["School portal", "ENT Île-de-France — Mon école numérique"],
  ["renouvellement-natation-2027.pdf", "AS_Montreuil_Natation_Fiche_Renouvellement_Inscription_2026-2027_Dauphins2.pdf"],
];

const RE = new RegExp(WORST.map(([a]) => a.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&")).join("|"), "g");
const MAP = Object.fromEntries(WORST);

/** Keys that hold identifiers, enums or times: never rewritten. */
const KEEP = /^(id|.*_id|.*_ids|icon|kind|state|group|tone|variant|type|sign|phase|classification|persona|asker|via|at|.*_at|footer_icon|link|from|to|time_zone|now|taken)$/;

export function worstCase<T>(v: T, key?: string): T {
  if (typeof v === "string") return (key && KEEP.test(key) ? v : v.replace(RE, (m) => MAP[m] ?? m)) as T;
  if (Array.isArray(v)) return v.map((x) => worstCase(x, key)) as T;
  if (v && typeof v === "object") {
    const o: Record<string, unknown> = {};
    for (const [k, x] of Object.entries(v)) o[k] = KEEP.test(k) && typeof x !== "object" ? x : worstCase(x, k);
    return o as T;
  }
  return v;
}
