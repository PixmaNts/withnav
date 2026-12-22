# Is it for you?

<img src="bosco-mark.svg" alt="" width="72" height="72">

[Ce guide en français](../fr/introduction.html)

Bosco is a program that you install on your Linux machine. You talk to it from a browser. It keeps a list of tasks and, at the set time, runs work that you have approved. It is a separate program from `nav`, and it is still young.

**Bosco’s page is in French only.** This guide quotes its buttons and screens exactly as displayed, with the English meaning in parentheses the first time on each page, for example **« Activer »** (activate).

## What it does

- It answers in a conversation, with the AI model you choose.
- It creates and follows tasks, for you or for itself.
- It runs **workflows**: series of steps that start on their own, for example every morning at 8:00.
- It writes to you on Telegram, if you set that up.

## What it does not do

- It never activates a workflow without you. It shows you a **card**, a box that asks for a decision, and waits for your click.
- It serves one person only. Every browser you connect has full access, like you.
- It does not provide a model. You need an API key from a provider, or a model server of your own.
- It only works while its program is running.

## What you need

- A Linux machine, `x86_64` or `aarch64`, switched on when Bosco must work.
- A terminal, and `systemd` to keep it running all the time.
- An API key, or a local server such as Ollama.

A subscription to a chat application usually does not give you an API key: check with your provider.

## The words of this guide

| Word | Meaning |
|---|---|
| **Persona** | Someone you talk to in Bosco, with its own role, model, permissions and folder. The Coordinator is the main one. |
| **Task** | A piece of work to do, given to you or to a persona. |
| **Workflow** | A series of steps that you approved, with what starts it. |
| **Run** | One pass of a workflow, from start to end. |
| **Card** | A request for a decision: approve a workflow, choose an answer. |
| **Mission** | A goal given to a persona, at a planned time. |

Next: [install Bosco](install.md).
