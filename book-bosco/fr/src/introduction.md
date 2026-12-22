# Est-ce pour vous ?

<img src="bosco-mark.svg" alt="" width="72" height="72">

[This guide in English](../en/introduction.html)

Bosco est un programme que vous installez sur votre machine Linux. Vous lui parlez depuis un navigateur. Il tient une liste de tâches et exécute, à l’heure dite, des travaux que vous avez approuvés.

## Ce qu’il fait

- Il répond dans une conversation, avec le modèle d’IA que vous choisissez.
- Il crée et suit des tâches, pour vous ou pour lui.
- Il exécute des **workflows** : des suites d’étapes qui partent toutes seules, par exemple chaque matin à 8 h.
- Il vous écrit sur Telegram, si vous le configurez.

## Ce qu’il ne fait pas

- Il n’active jamais un workflow sans vous. Il vous montre une **carte**, un encadré qui demande une décision, et attend votre clic.
- Il ne sert qu’une personne. Tout navigateur que vous connectez a un accès complet, comme vous.
- Il ne fournit pas de modèle. Il vous faut une clé d’API chez un fournisseur, ou un serveur de modèles chez vous.
- Il ne travaille que pendant que son programme tourne.

## Ce qu’il vous faut

- Une machine Linux, `x86_64` ou `aarch64`, allumée quand Bosco doit travailler.
- Un terminal, et `systemd` pour le laisser tourner en permanence.
- Une clé d’API, ou un serveur local comme Ollama.

Un abonnement à une application de discussion ne donne en général pas de clé d’API : vérifiez chez votre fournisseur.

## Les mots de ce guide

| Mot | Sens |
|---|---|
| **Persona** | Un interlocuteur de Bosco, avec son rôle, son modèle, ses droits et son dossier. Le Coordinateur est le principal. |
| **Tâche** | Un travail à faire, confié à vous ou à un persona. |
| **Workflow** | Une suite d’étapes approuvée par vous, avec ce qui la lance. |
| **Exécution** | Un passage d’un workflow, du départ à la fin. |
| **Carte** | Une demande de décision : approuver un workflow, choisir une réponse. |
| **Mission** | Un but confié à un persona, à une heure prévue. |

Suite : [installer Bosco](install.md).
