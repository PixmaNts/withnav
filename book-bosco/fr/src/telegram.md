# Utiliser Telegram

Avec un bot Telegram à vous, vous parlez au Coordinateur depuis votre téléphone et recevez les alertes.

## Configurer

Le coffre des secrets doit exister : c’est l’[étape 6 de l’installation](install.md#6-créer-le-coffre-des-secrets).

1. Dans Telegram, écrivez à `@BotFather`, envoyez `/newbot` et suivez ses questions. Il vous donne un jeton. Gardez ce bot pour Bosco seul.
2. Dans la page, ouvrez « Administration », « Réglages », puis « Configurer Telegram ».
3. Collez le jeton dans « Jeton du bot » et cliquez sur « Enregistrer le jeton ».
4. Cliquez sur « Tester la connexion ».
5. La page affiche un code court. Envoyez ce code, seul, à votre bot.
6. Cliquez sur « Détecter ». Repérez la conversation marquée « Cette conversation a envoyé votre code. », puis cliquez sur son bouton « C’est moi ».
7. Cochez « Canal activé », puis cliquez sur « Enregistrer le canal ». Le canal démarre aussitôt.

Écrivez à votre bot : le Coordinateur répond. Ce que vous lui aviez envoyé avant ce premier démarrage est ignoré.

## Recevoir les alertes

1. Dans « Réglages », ouvrez « Notifications Telegram ».
2. Cochez « Notifications activées ».
3. Cliquez sur « Enregistrer les réglages ». Le réglage vaut aussitôt.

Vous serez prévenu quand un workflow échoue ou s’arrête, quand une tâche automatique finit, ou quand les sauvegardes ratent. Une [source HTTP](triggers.md#un-flux-public) qui échoue à trois vérifications de suite est dite une fois ; son retour n’est pas annoncé. Six alertes au plus partent par heure ; « Notifications par heure (1 à 60) » change ce nombre. Au-delà, les alertes attendent le message suivant, sauf celle d’une source qui remarche entre-temps. Un message liste dix alertes au plus ; une dernière ligne dit alors combien il en manque (`and 3 more: see the web app.`). « En panne », dans « Aujourd’hui », montre toutes les pannes en cours.

- **Heures calmes** : de 22 h à 8 h, les messages automatiques arrivent sans son.
- **Résumé du matin** : à 8 h, un message liste ce qui est fait, bloqué ou à décider. Le tout premier ne sert que de point de départ. « Pas de résumé du matin » le supprime.

## Ce que vous pouvez faire

- Écrire au Coordinateur. Un message part après l’autre : attendez la réponse.
- Lire une réponse dessinée : elle arrive en texte, avec les mêmes chiffres.
- Envoyer `/new` pour repartir sur une nouvelle conversation.
- Répondre à la question d’un workflow avec les boutons.
- Demander au Coordinateur de créer une tâche et de vous en envoyer le résultat.

Pour parler aux autres personas, créez un groupe Telegram avec des sujets, ajoutez-y le bot comme administrateur, puis associez chaque sujet à un persona avec « Ajouter un sujet ».

## Autoriser depuis Telegram

Quand un persona a besoin de votre accord, le bot dit qui veut quoi, avec l’appel en entier, et des boutons « Autoriser une fois » et « Refuser ». « Toujours » n’apparaît que si la carte de la page le propose et que sa portée (quels appels, quels personas, quel dossier) tient en une phrase, écrite avant que vous appuyiez. Vous seul pouvez appuyer ; ce que vous écrivez ne répond à rien.

Un appel trop long, ou qui contient des caractères cachés ou trompeurs, ne peut qu’être refusé d’ici : autorisez-le sur la page. Après un redémarrage, ou si la demande a été réglée sur la page, un appui le dit et rien n’est exécuté. Les questions d’un persona se règlent sur la page.

Les demandes d’un [agent extérieur](outside-agents.md#répondre-à-une-demande-de-lagent) arrivent aussi ici.

## Envoyer des images

Envoyez une photo, avec ou sans légende, en privé ou dans un sujet : le persona la voit, comme une image jointe sur la page. La légende est votre message. Une phrase envoyée juste après un album fait partie du même message.

- Un album compte pour un seul message, avec huit images au plus. Les autres sont nommées.
- Une image envoyée comme fichier (PNG, JPEG, WebP ou GIF) est prise de la même façon.
- Une image pèse 3,75 Mo au plus, et une conversation en garde 64. Au-delà, écrivez `/new`.
- Le modèle du persona doit lire les images : sinon le bot le nomme et rien n’est enregistré.
- Si Bosco redémarre pendant la réception, l’envoi est perdu : le bot le dit au démarrage, renvoyez-le.

Bosco ne lit pas encore ici les messages vocaux, les vidéos, les autres fichiers, les autocollants, les positions ni ce qui est transféré. Le bot le dit, et la page prend les fichiers, si ce persona a le droit de lire. Ce qu’un autre bot écrit par votre compte est ignoré en silence.

## Ce que vous devez faire dans la page

- Approuver un workflow ou une source.
- Garder une réponse : « garde ça » écrit ici prépare la boîte dans la page.
- Accorder un droit à un persona, et autoriser ce que Telegram ne peut pas montrer en entier.
- Envoyer un fichier qui n’est pas une image.
- Lire une réponse qui prend plus de cinq minutes.

## Les messages en anglais

Une partie des réponses du bot n’est pas traduite.

| Début du message | Sens |
|---|---|
| `Not delivered: …` | Votre message n’a pas été traité. La suite dit pourquoi. |
| `Not delivered: the previous message … is still being worked on` | La réponse précédente n’est pas finie. Attendez-la, puis réécrivez. |
| `Not delivered: this persona is paused` | Reprenez-le dans « Personas ». |
| `Conversation closed.` | Votre prochain message ouvre une nouvelle conversation. |
| `… finished: … (done)` | Une tâche automatique est finie. |

Suite : [régler les personas et leurs droits](personas.md).
