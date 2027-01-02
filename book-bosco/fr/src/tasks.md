# Tâches, tâches programmées et rappels

Trois façons de faire faire, toutes dans « Travail ».

| Vous voulez | Créez | Un modèle travaille ? |
|---|---|---|
| Suivre une chose à faire : « tailler la haie » | Une **tâche** | Seulement si un persona la prend |
| Qu’un persona travaille à l’heure dite : « chaque lundi, compare le prix des courses » | Une **tâche programmée** | Oui, à chaque passage |
| Être prévenu : « payer la facture d’électricité » | Un **rappel** | Non |

Vous pouvez aussi le demander à Bosco dans une conversation.

## Ajouter une tâche

1. Dans « Travail », cliquez sur « Ajouter une tâche ».
2. Remplissez « Titre » et « Catégorie ».
3. Dans « Pour », choisissez vous ou un persona.
4. Ajoutez si besoin une échéance, ou les tâches à finir avant dans « Attend (facultatif) ».
5. Cliquez sur « Ajouter ».

Vos tâches apparaissent aussi dans « Aujourd’hui », avec « Terminer ».

**Confier une tâche à un persona ne la démarre pas.** Ouvrez-la, cliquez sur « Lancer » et confirmez. Il travaille seul, dans sa propre conversation, et sa réponse s’affiche sur la tâche. « Arrêter » interrompt le travail, sans défaire ce qui est fait. « Relancer » reprend une tâche échouée, ou arrêtée après avoir peut-être envoyé ou modifié quelque chose au-dehors : elle ne se rouvre pas, pour que rien ne reparte sans vous.

## Laisser un persona prendre ses tâches

1. Ouvrez « Personas » et choisissez le persona.
2. Activez « Tâches automatiques activées », puis enregistrez.

Chaque tâche est un appel au modèle, peut-être facturé. Au départ : une tâche à la fois par persona, quatre en tout, six par heure et par persona. Une tâche arrêtée ou échouée après avoir peut-être envoyé ou modifié quelque chose au-dehors ne part jamais toute seule, même reprise par vous puis rendue au persona : lancez-la vous-même. Ces limites se changent dans « Administration », « Réglages », « Tâches automatiques ».

## Lire les états

| État | Sens | Que faire |
|---|---|---|
| « À faire » | Attend la personne à qui elle est confiée | « Terminer », ou « Lancer » |
| « En cours » | Un persona travaille | Rien |
| « En attente » | Mise de côté par vous, ou attend un événement | Rien |
| « Bloquée » | Il manque un accord ou une information | Lisez « Bloquée parce que » |
| « Échouée » | N’a pas abouti | « Relancer » |
| « Terminée », « Annulée » | Finie | La rouvrir si besoin ; « Relancer » si « Arrêter » l’a coupée après un possible envoi |

« Tableau » montre des colonnes, et « Déplacer… » change l’état. « Liste » ajoute des filtres.

## Programmer une tâche

1. Sous « Tâches programmées », cliquez sur « Nouvelle tâche programmée ».
2. Choisissez le persona.
3. Écrivez le « But », comme dans une conversation.
4. Dans « Quand », choisissez « Une fois, dans… », « Toutes les… » ou « Une fois, le… ».
5. Cliquez sur « Programmer la tâche ».

Chaque passage est une tâche, avec sa réponse : « voir la tâche » l’ouvre.

- **Une tâche programmée agit comme les autres tâches sans vous**, avec les droits du persona, `bash` et `fetch` compris ([sans vous](personas.md)). Aucune question : ce qui demanderait votre accord est refusé. Tout ce qui n’est pas [reconnu risqué](answering.md#ce-qui-vous-est-demandé) passe, adresses web et outils déclarés en lecture seule compris : un message piégé peut en suggérer.
- « Arrêter les prochains » met fin à une tâche répétée. « Annuler » retire une tâche unique.
- Une réponse gardée « Redemandée » figure dans la même liste.
- Elle ne part que si Bosco tourne. Si elle a manqué plusieurs passages, elle ne part qu’une fois au retour de Bosco.

Pour des étapes précises, les mêmes à chaque fois, préférez un [workflow](workflows.md).

## Poser un rappel

1. Sous « Rappels », cliquez sur « Nouveau rappel ».
2. Écrivez le texte, par exemple `Sortir les poubelles`.
3. Choisissez « Quand », puis cliquez sur « Poser le rappel ».

À l’heure dite, il s’affiche dans « Aujourd’hui ». Cliquez sur « Lu » pour l’enlever.

**Un rappel ne part nulle part ailleurs** : ni Telegram, ni notification du navigateur. Pour être prévenu sur votre téléphone, demandez à Bosco un workflow à la même heure, qui vous [envoie le résultat d’une tâche](telegram.md#ce-que-bosco-vous-envoie).

Suite : [workflows et déclencheurs](workflows.md).
