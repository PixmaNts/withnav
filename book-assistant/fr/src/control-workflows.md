# Répondre, corriger, arrêter un workflow

## Répondre à une question

Un workflow peut s’arrêter pour vous demander un choix. La carte « Étape à confirmer » apparaît dans « Aujourd’hui » et, si vous l’avez configuré, sur Telegram.

1. Lisez les données affichées.
2. Cliquez sur la réponse voulue, ou sur « Refuser ».

L’exécution reprend aussitôt. Sans réponse dans l’heure, la question compte comme refusée et le workflow suit le chemin prévu pour un refus. La nuit, l’heure se compte à partir de la fin des heures calmes, sauf pour une question que le workflow a marquée comme urgente.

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

## Réparer un workflow arrêté après trois échecs

Après trois échecs de suite, le workflow passe à l’état « Invalide » et ne part plus. Un incident apparaît dans « Travail ».

1. Corrigez la cause : service arrêté, clé expirée, droit retiré.
2. Cliquez sur « Modifier avec le Coordinateur » et demandez une version corrigée.
3. Approuvez la carte. Le compte des échecs repart de zéro.

Le retirer puis le remettre en service ne suffit pas.

## Limiter le nombre d’exécutions

Demandez-le au Coordinateur, par exemple : `limite ce workflow à 5 exécutions par jour`. La carte affiche la limite. Une fois atteinte, les départs suivants sont ignorés jusqu’à minuit. Elle ne s’applique pas aux workflows lancés par une source HTTP.

## Effacement du détail

L’assistant efface le détail d’une exécution 30 jours après sa fin. La ligne reste dans la liste. Pour changer cette durée : « Administration », « Réglages », « Conservation des exécutions ».

Suite : [suivre les tâches](tasks.md).
