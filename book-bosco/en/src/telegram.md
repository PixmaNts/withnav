# Telegram

With a bot of your own, you talk to Bosco from your phone and receive what you asked for.

## Set it up

The secrets vault must exist: [step 6 of the installation](install.md#6-create-the-secrets-vault).

1. In Telegram, write to `@BotFather`, send `/newbot` and choose a name: it gives you a token. Keep this bot for Bosco alone.
2. In the page, open « Administration », « Réglages », « Telegram ».
3. Paste the token in **« Jeton du bot »** (bot token), click **« Enregistrer le jeton »** (save the token), then **« Tester la connexion »** (test the connection).
4. The page shows a code. Send that code, alone, to your bot.
5. Click **« Détecter »** (detect). Find **« Cette conversation a envoyé votre code. »** (this conversation sent your code), then click **« C’est moi »** (it’s me).
6. Tick **« Telegram activé »** (Telegram enabled), then click **« Enregistrer Telegram »** (save Telegram). It starts at once.

Anyone can write to a bot and give any name: trust the code.

For the bot’s messages to lead to the page, give its address in **« URL de l’interface web »** (web interface URL), on the same form, then save Telegram.

## What you can do

- Write to Bosco: `add a task: buy compost`. A message sent during an answer waits its turn.
- Read a display: it arrives as text, with the same figures.
- Send `/new` for a new conversation.
- [Answer](answering.md) questions and permissions.
- Talk to the other personas: create a group with topics, add the bot to it as an administrator, then link each topic to a persona with **« Ajouter un sujet »** (add a topic).

Of a conversation, Telegram shows what concerns you: questions, permissions, displays and the last text of the turn.

## What Bosco sends you

- The question of a workflow that has the right.
- An outside agent’s request.
- The result of a task, if you asked for it when it was created: `send me the result`.
- An app’s message.
- The announcement of a proposed app, with the link to accept it.

Failures, outages and missed backups stay in « Aujourd’hui ».

## Send images

Send a photo, with or without a caption. The caption is your message.

- Eight images at most per message, 3.9 MB each, 64 per conversation. After that, `/new`.
- The persona’s model must read images.
- Voice messages, videos, other files, stickers, locations and contacts are not read. The bot says so. Go through the page for a file.

## What is done in the page

- Accepting a proposal.
- Typing a secret: the bot only says it waits for you. **Do not send it on Telegram.**
- Answering an app’s « Envoyer ? ».
- Keeping a display, giving a right, allowing a call too long for one message.

## What may surprise you

- **« Pas reçu : … »** (not received): your message was not handled; what follows says why.
- A finished task with no answer to show is announced in English: `budget finished: … (…)`.
- If Bosco restarts while it receives an image, send it again.

Next: [personas, rights and secrets](personas.md).
