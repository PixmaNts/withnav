# Talk to a persona

1. Open **« Conversation »** (conversation).
2. Choose a persona.
3. Write your message, then click **« Envoyer »** (send).

**« Nouvelle conversation »** (new conversation) starts from scratch; the old ones stay in the list. **« Arrêter »** (stop) interrupts an answer. The **« Rechercher… »** (search) field searches the conversations of all personas.

## Who to talk to

A **persona** is a collaborator with its role, its model, its rights and its folder. **Bosco** is the original one: he alone prepares personas, workflows, apps and settings.

Three others are added in « Personas », with **« Ajouter un persona fourni »** (add a provided persona).

| Persona | What for |
|---|---|
| Bosco | Almost everything: « remind me of the water bill », « create a workflow » |
| Budget | Reason about figures you give it |
| Ops | Prepare technical work: it plans, it runs nothing |
| Shopper | Compare purchases: it never buys |

At the start, each one reads and writes in its own folder. **None reads a web page**: that right [is given](personas.md#give-a-right). Shopper uses a web search if you declare an MCP server named `searxng`.

When a persona needs you, see [Answer](answering.md).

## Attach a file

Add images or files to the message: at most eight images per message and 3.9 MB per image, 20 MB per file.

- An image is understood only by a model that reads images. Otherwise, the page tells you. If your model reads them and Bosco does not know it, tick **« Images »** (images) for it in « Administration », « Modèles ».
- A text file is read directly.
- The files stay in the persona’s folder, under `pieces-jointes/`, even if you delete the conversation.

## Get a table or a chart

Ask in your own words: `show me my grocery spending over the last 3 months`. Bosco shows a **display**: text, a list, a table, a chart.

It starts with **« Réponse composée par »** (answer composed by), with the persona and the model. Under each part, a line says where the values come from:

- **« Valeurs lues par Bosco »** (values read by Bosco): he took them himself from what was read.
- **« Donné par le modèle, non vérifié par Bosco »** (given by the model, not checked by Bosco): check them if they matter.

A **« Avertissement du modèle »** (warning from the model) is not a warning from Bosco: it may repeat a mail. Only links can be clicked.

## Keep an answer

1. Click **« Garde ça »** (keep this) under the display.
2. Choose a way:

| Way | What changes afterwards |
|---|---|
| **« Telle quelle »** (as it is) | Nothing. It is a dated copy |
| **« Recalculée »** (recomputed) | The figures, when you click **« Actualiser »** (refresh). No model: the words of the model disappear |
| **« Redemandée »** (asked again) | The whole answer, at the time you choose. Each time costs calls to the model |

3. Give a name, choose « Aujourd’hui » or a page of its own, then click **« Garder »** (keep).

- A way that is closed says why. A web page, a file or an MCP tool declared read-only is read again without a rule. A secret file, what one of your rules refuses or asks for, and an address of your network are not read again.
- **« Lue le »** (read on) is the date of the figures. If a new read fails, the old answer stays, with the reason.
- **« Renommer »** (rename), **« Donner une page »** (give it a page) and **« Retirer »** (remove) are under each kept answer.

## Shortcuts

Type `/` at the start of the message.

| Command | Effect |
|---|---|
| `/new` | New conversation |
| `/model` | Change the model for this conversation |
| `/skill` | Use a **skill**, a set of instructions the persona reads when it needs it |
| `/skills` | See the available skills |

Start with `//` to send a text that begins with a slash.

Next: [answer](answering.md).
