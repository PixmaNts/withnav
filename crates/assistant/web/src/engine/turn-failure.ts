/** Translate only the fixed turn diagnostics the host returns; preserve all other reasons verbatim. */
export function turnFailureFr(reason: string): string {
  if (reason.startsWith("the conversation outgrew the model's context window")) {
    return "La conversation ne tient plus dans le contexte du modèle. Commencez-en une nouvelle, choisissez un modèle au contexte plus grand, ou corrigez sa taille dans Administration › Modèles."
  }
  const cramped = reason.match(/^Chat alias '(.+)' cannot be used: context window .* leaves no room for input/s)
  if (cramped) {
    return `Le contexte de « ${cramped[1]} » est trop petit : il ne laisse pas de place à votre message. Corrigez son champ « Contexte » ou « Sortie max » dans Administration › Modèles, ou choisissez un autre modèle.`
  }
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
