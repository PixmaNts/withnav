# Talk to a persona

1. Open **« Conversation »** (conversation).
2. Choose a persona in the left column.
3. Write your message, then click **« Envoyer »** (send).

**« Nouvelle conversation »** (new conversation) starts from scratch. Old ones stay in the list. **« Arrêter »** (stop) interrupts an answer.

## Who to talk to

| Persona | What for |
|---|---|
| **« Coordinateur »** (Coordinator) | Almost everything: create tasks, propose workflows, read the state of the work. |
| Budget | Reason about figures you give it. |
| Ops | Prepare technical work. It plans, it runs nothing. |
| Shopper | Compare purchases. It never buys. |

At the start, each one can read and write in its own folder. **None can read a web page**: you add that permission, see [persona permissions](personas.md). Shopper can use a web search, but only if you declare a server named `searxng`.

## Answer a permission request

When a persona wants to use a tool, a box may ask for your agreement. Read what it wants to do, then choose:

- **« Une fois »** (once): this call only.
- **« Refuser »** (refuse): nothing happens. You can write why.
- A button that starts with `Always`, when offered: Bosco saves a rule and will not ask again for this case. The text of the button says which case.

Creating a task and proposing a workflow never offer this last button. To take back a rule, see [remove a permission](personas.md#remove-a-permission-you-gave).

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
