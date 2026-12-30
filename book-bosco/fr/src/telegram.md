# Telegram

Avec un bot à vous, vous parlez à Bosco depuis votre téléphone et recevez ce que vous avez demandé.

## Configurer

Le coffre des secrets doit exister : [étape 6 de l’installation](install.md#6-créer-le-coffre-des-secrets).

1. Dans Telegram, écrivez à `@BotFather`, envoyez `/newbot` et choisissez un nom : il vous donne un jeton. Gardez ce bot pour Bosco seul.
2. Dans la page, ouvrez « Administration », « Réglages », « Telegram ».
3. Collez le jeton dans « Jeton du bot », cliquez sur « Enregistrer le jeton », puis « Tester la connexion ».
4. La page affiche un code. Envoyez ce code, seul, à votre bot.
5. Cliquez sur « Détecter ». Repérez « Cette conversation a envoyé votre code. », puis cliquez sur « C’est moi ».
6. Cochez « Telegram activé », puis cliquez sur « Enregistrer Telegram ». Il démarre aussitôt.

N’importe qui peut écrire à un bot et se donner n’importe quel nom : fiez-vous au code.

Pour que les messages du bot mènent à la page, donnez son adresse dans « URL de l’interface web », sur le même formulaire, puis enregistrez Telegram.

## Ce que vous pouvez faire

- Écrire à Bosco : `ajoute une tâche : acheter du terreau`. Un message envoyé pendant une réponse attend son tour.
- Lire un affichage : il arrive en texte, avec les mêmes chiffres.
- Envoyer `/new` pour une nouvelle conversation.
- [Répondre](answering.md) aux questions et aux autorisations.
- Parler aux autres personas : créez un groupe avec des sujets, ajoutez-y le bot comme administrateur, puis liez chaque sujet à un persona avec « Ajouter un sujet ».

D’une conversation, Telegram montre ce qui vous concerne : questions, autorisations, affichages et le dernier texte du tour.

## Ce que Bosco vous envoie

- La question d’un workflow qui en a le droit.
- La demande d’un agent extérieur.
- Le résultat d’une tâche, si vous l’avez demandé à sa création : `envoie-moi le résultat`.
- Le message d’une app.
- L’annonce d’une app proposée, avec le lien pour l’accepter.

Les échecs, les pannes et les sauvegardes ratées restent dans « Aujourd’hui ».

## Envoyer des images

Envoyez une photo, avec ou sans légende. La légende est votre message.

- Huit images au plus par message, 3,9 Mo chacune, 64 par conversation. Ensuite, `/new`.
- Le modèle du persona doit lire les images.
- Les messages vocaux, vidéos, autres fichiers, autocollants, positions et contacts ne sont pas lus. Le bot le dit. Passez par la page pour un fichier.

## Ce qui se fait dans la page

- Accepter une proposition.
- Saisir un secret : le bot dit seulement qu’on vous l’attend. **Ne l’envoyez pas sur Telegram.**
- Répondre à « Envoyer ? » d’une app.
- Garder un affichage, donner un droit, autoriser un appel trop long pour un message.

## Ce qui peut surprendre

- « Pas reçu : … » : votre message n’a pas été traité ; la suite dit pourquoi.
- Une tâche finie sans réponse à montrer s’annonce en anglais : `budget finished: … (…)`.
- Si Bosco redémarre pendant qu’il reçoit une image, renvoyez-la.

Suite : [personas, droits et secrets](personas.md).
