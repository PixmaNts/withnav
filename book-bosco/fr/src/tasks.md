# Suivre les tâches

Les tâches sont dans « Travail ». Les vôtres apparaissent aussi dans « Aujourd’hui ».

## Ajouter une tâche

1. Dans « Travail », cliquez sur « Ajouter une tâche ».
2. Remplissez « Titre » et « Catégorie ».
3. Dans « Pour », choisissez vous ou un persona.
4. Ajoutez si besoin une échéance, ou des tâches à finir avant celle-ci dans « Attend (facultatif) ».
5. Cliquez sur « Ajouter ».

Vous pouvez aussi demander au Coordinateur de la créer.

**Confier une tâche à un persona ne la démarre pas.** Il faut la lancer, ou activer les tâches automatiques.

## Faire travailler un persona

1. Ouvrez la tâche.
2. Cliquez sur « Lancer », puis confirmez.

Le persona travaille seul, dans sa propre conversation. Sa réponse s’affiche sur la tâche. Pendant ce temps, il ne peut pas vous poser de question. Il ne lit le web ou n’exécute une commande que si vous lui avez donné ces droits ([ce qui est jugé](personas.md)). S’il ne peut pas avancer sans vous, la tâche devient « Bloquée ».

« Arrêter » interrompt le travail, sans défaire ce qui est fait. « Relancer » reprend une tâche échouée.

Une tâche confiée à un [agent extérieur](outside-agents.md#confier-un-travail-et-le-suivre) se suit ici, mais ne se relance jamais.

## Laisser un persona prendre ses tâches

1. Ouvrez « Personas » et choisissez le persona.
2. Dans « Tâches automatiques », activez « Tâches automatiques activées ».
3. Cliquez sur « Enregistrer ».

Il prend alors les tâches que vous ou le Coordinateur lui confiez. Chacune est un appel au modèle, peut-être facturé.

Au départ, Bosco se limite à une tâche à la fois par persona, quatre en tout, et six par heure et par persona. Ces limites se changent dans « Administration », « Réglages », « Tâches automatiques ».

Une tâche créée par un workflow ne part seule que si le workflow l’a demandé sur sa carte.

## Les états

| État | Sens | Que faire |
|---|---|---|
| « À faire » | Attend la personne à qui elle est confiée | « Terminer », ou « Lancer » pour un persona |
| « En cours » | Un persona travaille | rien |
| « En attente » | Mise de côté par vous, ou attend un événement | rien, ou « Remettre à faire » |
| « Bloquée » | Il manque un accord ou une information | lisez la raison sur la tâche |
| « Échouée » | N’a pas abouti | « Relancer » ou « Rouvrir » |
| « Terminée », « Annulée » | Finie | « Rouvrir » si besoin |

« Mettre en attente » demande un motif : vous seul décidez quand reprendre.

## Changer d’affichage

« Tableau » montre des colonnes. « Déplacer… » change l’état d’une carte. « Liste » ajoute des filtres par état, par personne et par type.

Suite : [poser un rappel ou une mission](reminders-missions.md).
