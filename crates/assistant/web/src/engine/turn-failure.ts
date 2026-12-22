/** Translate only the fixed turn diagnostics the host returns; preserve all other reasons verbatim. */
export function turnFailureFr(reason: string): string {
  switch (reason) {
    case "The model provider's quota is exhausted.":
      return "Quota du fournisseur épuisé. Choisissez un autre modèle pour ce persona ou attendez le renouvellement du quota."
    case "The model provider is temporarily unavailable.":
      return "Fournisseur de modèles temporairement indisponible. Attendez le rétablissement du service ou choisissez un autre modèle pour ce persona."
    case "The model provider is rate limiting requests.":
      return "Trop de requêtes pour ce fournisseur. Attendez quelques instants avant de relancer la tâche."
    case "The model provider refused authentication.":
      return "Authentification refusée par le fournisseur. Vérifiez ses identifiants ou choisissez un autre modèle pour ce persona."
    case "The persona's turn failed.":
      return "Le persona n’a pas pu terminer. Consultez sa conversation si elle est disponible."
    default:
      return reason
  }
}
