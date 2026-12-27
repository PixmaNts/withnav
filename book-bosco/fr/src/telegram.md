# Utiliser Telegram

Avec un bot Telegram à vous, vous parlez au Coordinateur depuis votre téléphone et recevez ce que vous avez demandé.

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

## Ce que Bosco vous envoie

Bosco vous écrit dans la conversation privée, tout de suite, un message à la fois :

- la question d’un workflow ou d’un persona qui attend votre réponse ;
- le résultat d’une tâche, si vous l’avez demandé à sa création ;
- le message d’une extension à qui vous avez permis de vous écrire ;
- l’annonce d’une extension proposée, avec le lien pour l’accepter ou la refuser sur la page.

D’une conversation, Telegram ne montre que ce qui vous concerne : les questions, les autorisations encore ouvertes, les réponses dessinées et le dernier texte du tour. Les commentaires écrits pendant que le persona travaille restent sur la page.

Le reste se lit dans la page : les échecs, les pannes et les sauvegardes ratées sont dans « Aujourd’hui ».

Pour que vos messages finissent par un lien vers la page, donnez son adresse dans « Réglages », « Lien dans Telegram ».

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
| `… finished: … (…)` | La tâche dont vous vouliez le résultat a fini sans réponse à montrer. |

Suite : [régler les personas et leurs droits](personas.md).
