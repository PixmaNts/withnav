# Bosco en deux minutes

<img src="bosco-mark.svg" alt="" width="72" height="72">

[This guide in English](../en/introduction.html)

Bosco est un assistant personnel. Vous l’installez sur une machine Linux à vous, puis vous lui parlez depuis un navigateur ou depuis Telegram.

## Ce qu’il fait

- Il répond dans une conversation, avec le modèle d’IA que vous choisissez.
- Il tient la liste de vos tâches et vous envoie des rappels.
- Il fait à l’heure dite un travail que vous lui confiez : « chaque lundi, compare le prix des courses ».
- Il rejoue des **workflows**, des suites d’étapes que vous avez acceptées : « chaque matin à 8 h, crée la tâche Arroser le jardin ».
- Il écrit des **apps**, de petits programmes à vous : un budget des factures, un suivi des plantes.

## Ce qu’il ne fait pas

- Il ne met rien en service sans vous. Ce qu’il prépare est une **proposition**, que vous acceptez ou écartez.
- Il ne sert qu’une personne. Tout navigateur que vous connectez a un accès complet, comme vous.
- Il ne fournit pas de modèle. Il vous faut une clé d’API chez un fournisseur, ou un serveur de modèles chez vous.
- Il ne travaille que pendant que son programme tourne.
- Il n’examine pas encore les textes venus de l’extérieur : un mail ou une page web peut contenir des ordres. [Ce que cela change](troubleshooting.md#les-textes-venus-de-lextérieur).
- Avant la version 1.0.0, il ne reprend pas les données d’un format précédent. [Avant de mettre à jour](backup-update.md#mettre-à-jour).

## Ce qu’il vous faut

- Une machine Linux, `x86_64` ou `aarch64`, allumée quand Bosco doit travailler.
- Un terminal, et `systemd` pour le laisser tourner en permanence.
- Une clé d’API, ou un serveur local comme Ollama.

Un abonnement à une application de discussion ne donne en général pas de clé d’API : vérifiez chez votre fournisseur.

## Où aller

| Vous voulez | Page |
|---|---|
| Commencer | [Installer Bosco](install.md), ou [sur NixOS](nixos.md) |
| Comprendre ce que Bosco vous demande | [Répondre](answering.md) |
| Connaître le sens d’un mot | [Glossaire](glossary.md) |

Suite : [installer Bosco](install.md).
