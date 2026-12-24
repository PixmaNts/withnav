# Répondre, corriger, arrêter un workflow

## Répondre à une question

Un workflow peut s’arrêter pour vous demander un choix. La carte « Étape à confirmer » apparaît dans « Aujourd’hui » et, si vous l’avez configuré, sur Telegram.

1. Lisez les données affichées, sous « Données de l’exécution ». Elles viennent du workflow, parfois d’un message reçu : ce n’est pas Bosco qui parle. « Les données exactes » les montre telles quelles.
2. Cliquez sur la réponse voulue, ou sur « Refuser ».

L’exécution reprend aussitôt. Sans réponse dans l’heure, la question compte comme refusée et le workflow suit le chemin prévu pour un refus. La nuit, l’heure se compte à partir de la fin des heures calmes, sauf pour une question que le workflow a marquée comme urgente.

Parfois, le workflow a trouvé plusieurs choses (cinq voitures, par exemple) et vous en fait choisir une. La carte montre la liste, avec un bouton « Choisir » par élément et « Aucun » à part ; sur Telegram, la liste est numérotée et chaque numéro a son bouton. La suite du workflow utilise l’élément tel que vous l’avez vu. Si rien n’a été trouvé, aucune question n’est posée et l’exécution le dit. Si la liste ne tient pas dans un message Telegram, choisissez dans Bosco. Dans Bosco, le lien d’un élément ouvre sa page ; sur Telegram, l’adresse est écrite en toutes lettres. La liste n’a pas encore d’images.

## Choisir la bonne commande

Toutes sont sur la page du workflow, dans « Workflows ».

| Vous voulez | Commande |
|---|---|
| Suspendre un moment | « Mettre en pause… », puis « Reprendre… » |
| Ne plus l’utiliser, sans perdre son historique | « Retirer ce workflow… », puis « Remettre en service… » |
| Arrêter un seul passage | « Exécutions », ouvrez la ligne, « Annuler cette exécution… » |
| Retrouver une ancienne version | « Versions », puis « Revenir à cette version » |

- **La pause** n’arrête pas ce qui a commencé. À la reprise, les départs manqués suivent la règle de rattrapage. La fenêtre de confirmation liste ce qui va partir.
- **Le retrait** ne rattrape rien au retour.
- **L’annulation** ne défait pas ce qu’un outil a déjà fait.
- **Une ancienne version** passe par une nouvelle carte à approuver.

Un workflow ne se supprime pas : retirez-le.

## Comprendre un échec

1. Ouvrez l’onglet « Exécutions ».
2. Ouvrez la ligne « Échouée ».
3. Lisez « Chemin » : la dernière étape donne la raison.

Une étape qui échoue arrête l’exécution. Il n’y a pas de nouvel essai automatique : le workflow repart à son prochain départ.

## Quand un service extérieur est en panne

Un service qui ne répond pas arrête l’exécution, mais ce n’est pas la faute du workflow : cela ne compte pas dans les trois échecs, et il réessaie à son prochain départ. C’est le cas d’une adresse introuvable, d’une connexion refusée ou coupée, d’une réponse trop lente, des réponses HTTP 429, 502, 503 et 504, et d’un serveur MCP non connecté.

Tant que la dernière exécution d’un workflow s’est arrêtée ainsi, « En panne » le montre dans « Aujourd’hui », avec l’étape et depuis quand. [Telegram](telegram.md#recevoir-les-alertes) vous prévient dès la première exécution, puis quand le workflow fonctionne de nouveau.

Toute autre réponse, comme une page introuvable (404) ou un accès refusé (401), est un échec.

## Réparer un workflow arrêté après trois échecs

Après trois échecs de suite, le workflow passe à l’état « Invalide » et ne part plus. Un incident apparaît dans « Travail ».

1. Corrigez la cause : page déplacée, clé expirée, réponse qui a changé de forme.
2. Cliquez sur « Modifier avec le Coordinateur » et demandez une version corrigée.
3. Approuvez la carte. Le compte des échecs repart de zéro.

Le retirer puis le remettre en service ne suffit pas.

## Limiter le nombre d’exécutions

Demandez-le au Coordinateur, par exemple : `limite ce workflow à 5 exécutions par jour`. La carte affiche la limite. Une fois atteinte, les départs suivants sont ignorés jusqu’à minuit.

## Effacement du détail

Bosco efface le détail d’une exécution 30 jours après sa fin. La ligne reste dans la liste. Pour changer cette durée : « Administration », « Réglages », « Conservation des exécutions ».

Suite : [ajouter une page à vous](extensions.md).
