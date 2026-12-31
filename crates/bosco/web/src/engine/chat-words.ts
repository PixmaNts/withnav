import type { ChatWords } from "@withnav/chat"
import { nameOf } from "./persona"
import { turnFailureFr } from "./turn-failure"

/** « 1 ligne », « 2 lignes »: French keeps the singular up to one. */
const many = (count: number, one: string, plural = `${one}s`) => `${count} ${count > 1 ? plural : one}`

const SOURCE: Record<string, string> = {
  config: "la configuration", header: "la définition du persona", default_agent: "le persona par défaut", parent: "la conversation d’origine",
  layer_preference: "la préférence de niveau", model_default: "le réglage du modèle", override: "un choix pour cette conversation",
}

/** The kinds of dangerous action, by the name the runtime and a saved « Toujours » give them. */
const DANGER_FR: Record<string, string> = {
  deletion: "suppression", disks: "disques et volumes", services: "services et processus (arrêt et redémarrage de la machine compris)", containers: "conteneurs",
  git_history: "historique git", system: "système et paquets", permissions: "droits des fichiers",
  data_out: "envoi de données", sensitive_files: "fichiers sensibles", database: "base de données",
}

export const dangerFr = (name: string) => DANGER_FR[name] ?? name.replace(/^mcp__(.+?)__(.+)$/, "l’outil $2 ($1), qui peut modifier quelque chose")

/** The reasons asked most, in words. Any other stays as the runtime says it. */
export function permissionReasonFr(raw: string): string {
  // The decision model's scores are for the trace, not for the owner.
  const reason = raw.replace(/ \(scores: .*\)$/s, "")
  const risk = /^this call is dangerous: (.+)$/.exec(reason)
  if (risk) return `Action à risque : ${risk[1]!.split(", ").map(dangerFr).join(", ")}.`
  if (reason === "a permission rule asks for this call") return "Une de vos règles demande votre accord pour cet appel."
  if (reason === "this call needs your approval") return "Cet appel demande votre accord à chaque fois."
  const secret = /^(.+) is a credential; /s.exec(reason)
  if (secret) return `${secret[1]} est un fichier secret : votre accord est demandé à chaque fois.`
  const unknown = /^(.+) cannot be resolved, so /s.exec(reason)
  if (unknown) return `${unknown[1]} ne peut pas être vérifié : on ne sait pas quel fichier il désigne.`
  const own = /^(.+?) is WithNav's own /s.exec(reason)
  if (own) return `${own[1]} fait partie de la configuration ou de la base de Bosco : votre accord est demandé.`
  if (reason === "no permission rule covers this call") return "Aucune règle ne dit si cet appel est permis : à vous de décider."
  if (reason.startsWith("the file was changed after this was asked")) return "Le fichier a été modifié depuis la demande : autoriser maintenant remplacera son contenu."
  const again = /^(\S+) was called (\d+) times in a row with the same arguments$/.exec(reason)
  if (!again) return reason
  return `« ${again[1]} » est appelé pour la ${again[2]}e fois de suite avec les mêmes paramètres : la réponse tourne peut-être en rond. « Une fois » laisse passer cet appel. « Refuser » l’arrête, avec ceux prévus juste après lui.`
}

/** The chat's words, in Bosco: everything nav's chat says besides its labels, in French. */
export const CHAT_WORDS_FR: ChatWords = {
  agentName: (id) => (id === "captain" ? "Vous" : nameOf(id)),
  cancel: "Annuler",
  code: null,
  composer: {
    commands: "Commandes",
    commandRows: {
      new: { description: "Commencer une nouvelle conversation", args: "" },
      model: { description: "Choisir le modèle de cette conversation", args: "[modèle]" },
      skill: { description: "Utiliser un skill avec votre message", args: "<nom> [demande]" },
      skills: { description: "Voir les skills de cette conversation", args: "" },
      theme: { description: "Choisir le thème de couleurs", args: "" },
    },
    message: "Votre message",
    notHere: (name) => `/${name} n’est pas une commande ici. Commencez la ligne par // pour l’envoyer comme texte.`,
    takesNoArguments: (name) => `/${name} ne prend rien après la commande.`,
    skillUsage: "Écrivez : /skill <nom> [demande]",
    applySkill: (skill) => `Utilisez le skill ${skill}.`,
    switchAgent: "Changer de persona",
    model: "Modèle de cette conversation",
    delegate: "Déléguer",
    delegateHint: "Demander de faire le travail au lieu de vous guider",
    contextHint: (estimate, window, budget) => `Taille estimée de la prochaine demande : ${estimate} sur ${window} (limite d’entrée : ${budget}).`,
    contextDetail: null,
    stop: "Arrêter",
    stopHint: "Arrêter la conversation (votre prochain message la reprend)",
    send: "Envoyer",
    imagesRefused: "Cette conversation n’accepte pas les images.",
    readOnly: "Cette conversation est en lecture seule.",
  },
  picker: {
    title: "Modèle de cette conversation",
    search: "Chercher un modèle",
    close: "Fermer",
    list: "Modèles disponibles",
    noMatch: "Aucun modèle ne correspond.",
    noModels: "Le serveur ne propose aucun modèle.",
    groupCount: (count) => many(count, "modèle"),
    direct: "(direct)",
    variants: (names) => `variantes : ${names}`,
    noVariants: "sans variante",
    tools: "outils",
    parallel: "en parallèle",
    active: "en cours",
    unassigned: "aucun modèle",
    variant: "Variante",
    off: "aucune",
    offHint: "Sans variante",
    noneOffered: "aucune proposée",
    noneForModel: "Ce modèle n’a pas de variante.",
    source: (source) => SOURCE[source] ?? source,
    switchToEdit: (agent) => `Passez à ${agent} pour changer son modèle ici.`,
    noOwnModel: (agent) => `${agent} n’a pas de modèle à lui.`,
    overriddenDetail: (agent, model) => `Choix pour cette conversation ; ${agent} garde ${model}.`,
    sameAs: (source) => `Comme ${source}.`,
    overriddenFoot: (agent) => `${agent} : modèle choisi pour cette conversation`,
    foot: (agent, source) => `${agent} : modèle donné par ${source ?? "le serveur"}`,
    backToConfig: "Revenir au réglage",
    notActive: (agent) => `${agent} ne répond pas dans cette conversation`,
    switchTo: (agent) => `Passer à ${agent}`,
  },
  palette: { back: "Retour", escape: "échap", noMatch: "Aucun résultat.", nothing: "Rien à afficher." },
  tools: {
    lines: (count) => many(count, "ligne"),
    matches: (count) => many(count, "résultat"),
    files: (count) => many(count, "fichier"),
    tools: (count) => many(count, "outil"),
    done: "terminé",
    running: "en cours",
    denied: "refusé",
    interrupted: "interrompu",
    failed: "échec",
    // Bosco's tool lines do not say who allowed the call.
    instinct: "",
    metacognition: "",
    captain: "",
    openApp: "Ouvrir",
    openAppHint: (server, tool) => `Ouvrir ${server} (${tool}) à côté`,
    preview: (name, index) => `Agrandir l’aperçu ${index} de ${name}`,
    enlarge: "Agrandir",
    shrink: "Réduire",
    openChild: (agent) => `Ouvrir ${agent}`,
  },
  transcript: {
    duration: null,
    delegation: "Délégation",
    skill: (name) => `skill ${name}`,
    thinking: "Réflexion en cours. Cela peut prendre une minute.",
    reasoning: "Réflexion",
    question: "Question",
    failed: (error) => (error ? turnFailureFr(error) : "Le tour a échoué."),
    stopped: "Réponse interrompue avant la fin.",
    model: (model) => `Modèle : ${model}`,
    variant: (variant) => `Variante : ${variant ?? "aucune"}`,
    agent: (agent, model) => `${nameOf(agent)} · ${model}`,
    compacted: (before, after) => `Contexte résumé : environ ${before} → ${after} jetons`,
    outOfSteps: (limit: number | undefined) => `En pause : ce tour a utilisé toutes ses étapes${limit === undefined ? "" : ` (limite : ${limit})`}.`,
    watchdog: (reason) => `En pause par la surveillance : ${reason}`,
  },
  permission: {
    reason: permissionReasonFr,
    group: (agent, tool) => `Autorisation : ${nameOf(agent)} veut utiliser ${tool}`,
    shortened: "Le serveur a raccourci la demande ; elle n’est pas affichée en entier.",
    replaceAll: "Remplace toutes les occurrences de l’ancien texte.",
    run: "Exécuter",
    write: "Écrire",
    edit: "Modifier",
    once: "Une fois",
    reject: "Refuser",
    rejectMessage: "Motif du refus (facultatif)",
    tooLong: "Le motif dépasse 2048 octets.",
    bytes: (used) => `${used} / 2048 octets`,
    hold: "Me laisser décider",
    ignore: "Ignorer",
    sending: "Envoi…",
    inParent: "En attente d’une réponse dans la conversation d’origine.",
    ignored: "Sans réponse : l’appel n’a pas été exécuté.",
    reviewCancelled: "Relecture annulée : vous avez répondu avant.",
    reliedOn: (basis) => `Sur la base de : ${basis}`,
    consequence: (consequence) => `Conséquence : ${consequence}`,
    waitingForYou: "Vous attend",
    held: "La relecture s’est arrêtée : à vous de décider.",
    noReview: "Pas de relecture : à vous de décider.",
    allowedOnce: "Autorisé une fois.",
    allowedSkill: "Script de ce skill autorisé sur cette machine.",
    allowedConfig: "Configuration autorisée pour cette conversation.",
    allowedSite: "Autorisé pour ce site.",
    allowedFolder: "Autorisé pour ce dossier.",
    notSaved: (why) => `« Toujours » non enregistré : ${why ?? "erreur inconnue"}. Exécuté une fois.`,
    allowedAlways: "Toujours autorisé.",
    denied: "Refusé.",
    cancelled: "Annulé : le tour s’est arrêté avant votre réponse.",
    expired: "Expiré : la conversation a redémarré.",
    stale: "Cette demande n’attend plus : elle a reçu une réponse, a été annulée ou a expiré.",
  },
  question: {
    title: "Question",
    answered: "Répondu",
    recommended: "Conseillé",
    other: "Autre réponse…",
    ignore: "Ignorer",
    ignored: "Sans réponse.",
    send: "Envoyer",
    sending: "Envoi…",
    inParent: "En attente d’une réponse dans la conversation d’origine.",
    readOnly: "Cette conversation est en lecture seule.",
  },
}
