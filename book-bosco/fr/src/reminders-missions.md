# Poser un rappel ou une mission

Les deux sont en bas de « Travail », sous « Rappels et missions ».

- Un **rappel** vous prévient. Il ne fait rien d’autre et n’appelle aucun modèle.
- Une **mission** fait travailler un persona à l’heure dite. Chaque passage est un appel au modèle, peut-être facturé.

## Poser un rappel

1. Cliquez sur « Nouveau rappel ».
2. Écrivez le texte dans « Rappel ».
3. Dans « Quand », choisissez une fois ou à intervalle régulier.
4. Cliquez sur « Poser le rappel ».

À l’heure dite, il s’affiche dans « Aujourd’hui ». Cliquez sur « Lu » pour l’enlever.

**Un rappel n’est envoyé nulle part** : ni notification du navigateur, ni Telegram. Vous le voyez quand la page est ouverte.

## Programmer une mission

1. Cliquez sur « Nouvelle mission ».
2. Choisissez le persona.
3. Écrivez le but, comme vous le diriez dans une conversation.
4. Dans « Quand », choisissez une fois ou à intervalle régulier.
5. Cliquez sur « Programmer la mission ».

À chaque passage, une tâche garde la réponse. « voir la tâche » l’ouvre. Pendant une mission, le persona ne peut ni vous poser de question, ni exécuter de commande, ni ouvrir une page avec `fetch`. Ce qui demanderait votre accord lui est refusé ; il essaie autrement, et la tâche devient « Bloquée » s’il ne peut pas finir.

« Arrêter les prochains » met fin à une mission répétée. « Annuler » retire une mission unique.

Une réponse que vous avez gardée « Redemandée » figure aussi dans cette liste : l’arrêter ici cesse de reposer la question, et la réponse reste.

## Mission ou workflow ?

Prenez une mission pour une demande simple et ouverte, dont chaque réponse peut différer. Prenez un [workflow](first-workflow.md) pour une heure fixe chaque jour, ou pour des étapes précises : il fait la même chose à chaque fois, et ne paie le modèle que si une étape l’utilise.

Suite : [utiliser Telegram](telegram.md).
