/**
 * What each warning and blocker code of a pause preview means to the owner. A code without a sentence here is unknown:
 * its risk cannot be told, so nothing can be confirmed (workflow-pause-api.ts).
 */

export const WARNING: Record<string, (n: number | null) => string> = {
  started_may_continue: (n) => n === null ? "Des exécutions déjà démarrées peuvent continuer ou être récupérées, et entraîner des coûts."
    : n === 1 ? "1 exécution déjà démarrée peut continuer ou être récupérée, et entraîner des coûts." : `${n} exécutions déjà démarrées peuvent continuer ou être récupérées, et entraîner des coûts.`,
  legacy_held_not_delivered: (n) => n === null ? "D’anciennes exécutions retenues sans version ne seront jamais libérées."
    : n === 1 ? "1 ancienne exécution retenue sans version ne sera jamais libérée." : `${n} anciennes exécutions retenues sans version ne seront jamais libérées.`,
  queued_runs: (n) => n === null ? "Des exécutions en file peuvent démarrer à la reprise, chacune sur sa version enregistrée."
    : n === 1 ? "1 exécution en file peut démarrer à la reprise, sur sa version enregistrée." : `${n} exécutions en file peuvent démarrer à la reprise, chacune sur sa version enregistrée.`,
  cancel_requested: (n) => `${n === null ? "Des exécutions ont" : n === 1 ? "1 exécution a" : `${n} exécutions ont`} une annulation demandée ; l’étape en cours peut encore finir.`,
  source_stopped: () => "La source webhook est arrêtée et le restera : aucun nouvel événement n’arrivera.",
  source_not_bound: () => "La source webhook n’est pas liée à la version active de ce workflow : aucun nouvel événement ne lui arrivera.",
  persona_unavailable: () => "Le persona du workflow est en pause ou absent : rien ne démarrera tant qu’il l’est.",
  runtime_checks_apply: () => "Les contrôles existants restent appliqués aux actions concernées. Les ressources et les droits peuvent changer.",
}
export const BLOCKER: Record<string, (n: number | null, limit: number) => string> = {
  workflow_not_enabled: () => "Le workflow n’est pas actif.",
  no_active_version: () => "Le workflow n’a pas de version active.",
  version_drift: () => "Des exécutions attendent sur une autre version que la version active.",
  already_paused: () => "Le workflow est déjà en pause.",
  not_paused: () => "Le workflow n’est pas en pause.",
  persona_unavailable: () => "Le persona du workflow est en pause ou absent : remettez-le en route d’abord.",
  backlog_over_limit: (n, limit) => `${n === null ? "Trop d’exécutions" : `${n} exécutions`} non terminées, plus que la limite de ${limit} : l’action est refusée.`,
  revision_exhausted: () => "Ce contrôle ne peut plus changer d’état.",
}
