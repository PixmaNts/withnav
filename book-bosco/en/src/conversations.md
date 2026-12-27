# Talk to a persona

1. Open **« Conversation »** (conversation).
2. Choose a persona in the left column.
3. Write your message, then click **« Envoyer »** (send).

**« Nouvelle conversation »** (new conversation) starts from scratch. Old ones stay in the list. **« Arrêter »** (stop) interrupts an answer.

## Who to talk to

A new installation has the Coordinator only. The three others are added in **« Personas »**, under **« Ajouter un persona fourni »** (add a provided persona), and are available at once.

| Persona | What for |
|---|---|
| **« Coordinateur »** (Coordinator) | Almost everything: create tasks, propose workflows, read the state of the work. |
| Budget | Reason about figures you give it. |
| Ops | Prepare technical work. It plans, it runs nothing. |
| Shopper | Compare purchases. It never buys. |

At the start, each one can read and write in its own folder. **None can read a web page**: you add that permission, see [persona permissions](personas.md). Shopper can use a web search, but only if you declare a server named `searxng`.

## Get an answer as a picture

Ask in your own words, for example `montre-moi en image mes dépenses en courses sur les 3 mois` (show me my grocery spending over 3 months as a picture). The Coordinator draws its answer in the conversation: a chart, a table, a list. It also does so by itself when the answer compares several figures.

The answer starts with **« Réponse composée par »** (answer composed by), with the persona and the model. Under each part, a line says where it comes from:

- **« Valeurs lues par Bosco »** (values read by Bosco): Bosco took the figures itself from what was read. The model only chose the names and the units.
- **« Donné par le modèle, non vérifié par Bosco »** (given by the model, not checked by Bosco): the figures and the sentences go through the model. Check them if they matter.

An **« Avertissement du modèle »** (warning from the model) is never a warning from Bosco: it may repeat an email. Words Bosco takes from outside stand in quotation marks.

Nothing in a drawn answer can be pressed. Only links to pages open.

## Keep an answer

1. Click **« Garde ça »** (keep this) under the answer. You can also write it: the Coordinator then prepares the box.
2. Choose how:

| Way | What changes afterwards |
|---|---|
| **« Telle quelle »** (as it is) | Nothing. It is a dated copy. |
| **« Recalculée »** (recomputed) | The figures, when you click **« Actualiser »** (refresh). No model is called. All the words of the model disappear, titles included: they were about the old figures. The names become those of the data: in French for Bosco’s own fields (tasks, workflows, reminders…), unchanged for an outside tool. A unit such as € stays, and the line says the model gave it. |
| **« Redemandée »** (asked again) | The whole answer. Bosco reads again, then puts your question to the model again, at the time you choose. Each time takes up to five calls to the model, which may be billed. |

3. Read the name it proposes, and change it if you want.
4. Choose **« Aujourd’hui »** (today) or **« Une page à elle »** (a page of its own), then click **« Garder »** (keep).

Bosco ticks the way that fits. When a way is closed, it says why:

- A read of a file, of the web or of an MCP server asks for your agreement each time. Give it the `Always` rule, and the way opens.
- The tool comes from an MCP server that does not declare that it only reads. Bosco does not run it again without you: only **« Telle quelle »** is left.

**« Relu à chaque fois »** (read again each time) shows what Bosco will do again for the way you chose. Dates written in a read stay the same.

**« Lue le »** (read on) gives the date of the figures, not of the day you kept the answer. If a refresh fails, the old answer stays, with its date and the reason. The same happens when you take back a rule, or when an MCP server changed the tool or its configuration changed (address, command, environment or headers). **« Renommer »** (rename), **« Donner une page »** (give it a page) and **« Retirer »** (remove) are under each kept answer.

## Answer a permission request

Bosco asks nothing for what stays with it: reading your tasks, workflows or its settings, showing an answer, asking you a question, preparing a proposal (which you then accept or discard). For what acts, creates work, reads elsewhere or sends, a box may ask for your agreement. Read what it wants to do, then choose:

- **« Une fois »** (once): this call only.
- **« Refuser »** (refuse): nothing happens. You can write why.
- A button that starts with `Always`, when offered: Bosco saves a rule and will not ask again for this case. The text of the button says which case.

Creating a task never offers this last button. To take back a rule, see [remove a permission](personas.md#remove-a-permission-you-gave).

> **Good to know.** Two optional settings can make Bosco decide in your place: a model of type **« Décision »** (decision), or a **« Réflexion d’arrière-plan »** (background thinking) model, in **« Administration »** (administration), **« Rôles »** (roles). Without them, you decide. With the second one, the box shows **« Me laisser décider »** (let me decide) so you can take over.

## Attach a file

Add images or files to a message, at most 20 MB per file.

- An image is understood only by a model that reads images. Otherwise, the page tells you, before you send it or under the answer.
- If your model reads them and Bosco does not know it, tick **« Images »** (images) for it in **« Administration »** (administration), **« Modèles »** (models), then write a new message in the same conversation.
- A text file is read directly.
- A PDF or a spreadsheet is saved, but at the start the personas cannot read it.

The files stay in the persona’s folder, under `pieces-jointes/`, even if you delete the conversation.

## Shortcuts

Type `/` at the start of the message:

| Command | Effect |
|---|---|
| `/new` | New conversation |
| `/model` | Change the model for this conversation |
| `/skill` | Use a **skill**, a set of instructions given to the persona |
| `/skills` | See the available skills |

Start with `//` to send a text that begins with a slash.

The **« Rechercher… »** (search) field, above the list, searches the conversations of all personas.

Next: [create your first workflow](first-workflow.md).
