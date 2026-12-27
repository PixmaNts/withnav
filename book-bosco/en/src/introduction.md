# Bosco in two minutes

<img src="bosco-mark.svg" alt="" width="72" height="72">

[Ce guide en français](../fr/introduction.html)

Bosco is a personal assistant. You install it on a Linux machine of your own, then you talk to it from a browser or from Telegram.

## What it does

- It answers in a conversation, with the AI model you choose.
- It keeps the list of your tasks and sends you reminders.
- At the set time, it does work you gave it: « every Monday, compare the price of the shopping ».
- It replays **workflows**, series of steps you have approved: « every morning at 8:00, create the task Water the garden ».
- It writes **apps**, small programs of your own: a budget from your bills, a log of your plants.

## What it does not do

- It puts nothing into service without you. What it prepares is a **proposal**, which you accept or dismiss.
- It serves one person only. Every browser you connect has full access, like you.
- It does not provide a model. You need an API key from a provider, or a model server of your own.
- It only works while its program runs.
- It does not examine texts that come from outside yet: a mail or a web page may hold orders. [What that changes](troubleshooting.md#texts-from-outside).
- Before version 1.0.0, it does not take the data of an earlier format. [Before you update](backup-update.md#update).

## What you need

- A Linux machine, `x86_64` or `aarch64`, switched on when Bosco must work.
- A terminal, and `systemd` to keep it running all the time.
- An API key, or a local server such as Ollama.

A subscription to a chat application usually does not give you an API key: check with your provider.

## Where to go

| You want to | Page |
|---|---|
| Start | [Install Bosco](install.md), or [on NixOS](nixos.md) |
| Understand what Bosco asks you | [Answer](answering.md) |
| Know what a word means | [Glossary](glossary.md) |

Next: [install Bosco](install.md).
