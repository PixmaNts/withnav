# Use Telegram

With a Telegram bot of your own, you talk to the Coordinator from your phone and receive what you asked for.

## Set it up

The secrets vault must exist: it is [step 6 of the installation](install.md#6-create-the-secrets-vault).

1. In Telegram, write to `@BotFather`, send `/newbot` and follow its questions. It gives you a token. Keep this bot for Bosco only.
2. In the page, open **« Administration »** (administration), **« Réglages »** (settings), then **« Configurer Telegram »** (set up Telegram).
3. Paste the token in **« Jeton du bot »** (bot token) and click **« Enregistrer le jeton »** (save the token).
4. Click **« Tester la connexion »** (test the connection).
5. The page shows a short code. Send this code, alone, to your bot.
6. Click **« Détecter »** (detect). Find the conversation marked **« Cette conversation a envoyé votre code. »** (this conversation sent your code), then click its **« C’est moi »** (it’s me) button.
7. Tick **« Canal activé »** (channel enabled), then click **« Enregistrer le canal »** (save the channel). The channel starts at once.

Write to your bot: the Coordinator answers. What you sent it before this first start is ignored.

## What Bosco sends you

Bosco writes to you in the private chat, at once, one message at a time:

- the question of a workflow or a persona that waits for your answer;
- the result of a task, if you asked for it when it was created;
- the message of an extension you allowed to write to you;
- the announcement of a proposed extension, with the link to accept or refuse it on the page.

Of a conversation, Telegram shows only what concerns you: questions, permissions still open, drawn answers and the last text of the turn. Comments written while the persona works stay on the page.

Everything else is read in the page: failures, outages and missed backups are in **« Aujourd’hui »** (today).

To end these messages with a link to the page, give its address in **« Réglages »**, **« Lien dans Telegram »** (link in Telegram).

## What you can do

- Write to the Coordinator. One message is handled after another: wait for the answer.
- Read a drawn answer: it arrives as text, with the same figures.
- Send `/new` to start a new conversation.
- Answer a workflow’s question with the buttons.
- Ask the Coordinator to create a task and send you its result.

To talk to the other personas, create a Telegram group with topics, add the bot to it as an administrator, then link each topic to a persona with **« Ajouter un sujet »** (add a topic).

## Allow from Telegram

When a persona needs your consent, the bot says who wants what, with the whole call, and buttons **« Autoriser une fois »** (allow once) and **« Refuser »** (refuse). **« Toujours »** (always) appears only when the page’s card offers it and its reach (which calls, which personas, which folder) fits one sentence, written before you press. Only you can press; what you write answers nothing.

A call that is too long, or holds hidden or misleading characters, can only be refused from here: allow it on the page. After a restart, or once the request was settled on the page, a press says so and nothing runs. A persona’s questions are settled on the page.

Requests from an [outside agent](outside-agents.md#answer-a-request-from-the-agent) arrive here too.

## Send images

Send a photo, with or without a caption, in private or in a topic: the persona sees it, like an image attached in the page. The caption is your message. A sentence sent right after an album is part of the same message.

- An album counts as one message, with eight images at most. The others are named.
- An image sent as a file (PNG, JPEG, WebP or GIF) is taken the same way.
- An image weighs 3.75 MiB at most, and a conversation keeps 64. Beyond that, send `/new`.
- The persona’s model must read images: otherwise the bot names it and nothing is stored.
- If Bosco restarts while receiving, what you sent is lost: the bot says so at start, send it again.

Bosco does not read voice messages, videos, other files, stickers, locations or forwarded content here yet. The bot says so, and the page takes files if that persona may read them. What another bot writes through your account is ignored without a reply.

## What you must do in the page

- Approve a workflow or a source.
- Keep an answer: « garde ça » (keep this) written here prepares the box in the page.
- Give a right to a persona, and allow what Telegram cannot show whole.
- Send a file that is not an image.
- Read an answer that takes more than five minutes.

## Messages in French

The bot’s replies about what you send are in French (images, files) or in English (`Not delivered: …`) and say why.

| Message contains | Meaning |
|---|---|
| `Une exécution attend votre choix` | A workflow asks a question. Answer with a button before the time given. |
| `Cette question a déjà reçu une réponse.` | This question was already answered. |
| `(suite dans l'application)` | The rest of the text is in the page. |
| `ne lit pas encore` | Bosco does not read this kind of message or file here. |
| `ne lit pas les images` | The persona’s model does not see images. |
| `Pas reçu : …` | Your image was not taken: a turn is under way, a card waits, or the persona is paused. |
| `limite de 64 images` | The conversation is full of images: send `/new`. |
| `a redémarré pendant qu’il recevait` | What you sent is lost: send it again. |
| `Not delivered: …` | Your message was not handled. What follows says why. |
| `Conversation closed.` | Your next message opens a new conversation. |
| `… finished: … (…)` | The task whose result you asked for ended with no answer to show. |

Next: [set up personas and their permissions](personas.md).
