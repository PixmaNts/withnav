# Personas, droits et secrets

Vous décidez qui travaille, avec quel modèle et avec quels outils.

Ouvrez « Personas », choisissez un persona, changez, puis cliquez sur « Enregistrer ». Cela vaut dès votre prochain message, dans les conversations ouvertes aussi. Un droit retiré est refusé tout de suite.

## Changer le rôle ou le modèle

- « Rôle » dit au persona qui il est et ce qu’il fait. Écrivez à la deuxième personne : « Vous tenez le budget de la maison ».
- « Modèle de ce persona » remplace le modèle par défaut.
- « N’utiliser que ce modèle » : tout ce qui lit ses conversations passe par son modèle, ou n’est pas fait. Aucun autre ne le remplace, même en panne. Le détail est sous « Qui lit ce que lit … », avec le nom du persona.

## Donner un droit

Un **droit** est ce qu’un persona peut utiliser. Sous « Droits (outils) », une case cochée permet l’outil ; il peut encore demander votre accord à chaque appel.

| Vous voulez | Groupe | Outil |
|---|---|---|
| Lire une page web | « Web » | `fetch` |
| Exécuter des commandes | « Shell » | `bash` |
| Des affichages | « Affichages » | le groupe |
| Poser des rappels | « Rappels » | `reminder_create` |
| Confier un travail à un autre persona | « Délégation » (Bosco seul) | `persona_delegate` |
| Envoyer une note à un workflow | « Notes vers un workflow » (Bosco seul) | `workflow_run_note` |

Bosco prépare d’origine les personas, workflows, apps, tâches programmées, réglages et connexions. Il ne fait que les proposer.

- **`bash` exécute des commandes avec votre compte.** Le dossier du persona ne l’enferme pas.
- « Accès » sur « Lecture seule » retire les outils qui écrivent et `bash`, mais ne change rien aux outils des serveurs MCP.
- **Sans vous**, un persona qui a `bash` ou `fetch` les utilise aussi pour ses tâches, programmées comprises. Ce qui n’est pas risqué passe ; un [appel risqué](answering.md#ce-qui-vous-est-demandé) que vous n’avez pas autorisé « toujours » est refusé, et la tâche dit lequel. Pour qu’une tâche puisse le faire, faites-le une fois dans une conversation et répondez « Toujours autoriser ».
- **Sur une autre machine**, « Shell » permet `ssh` vers les machines que le compte de Bosco sait déjà joindre. Vous ouvrez l’accès vous-même ([sur NixOS](nixos.md#lui-ouvrir-une-autre-machine)).

## Changer les réglages en le demandant

Écrivez à Bosco : `garde une semaine de détail des exécutions`. Il propose le changement, avec chaque réglage avant et après. Rien ne change avant « Enregistrer ».

Il peut proposer les tâches automatiques, le fuseau horaire, les résumés des conversations, la conservation et les sauvegardes. Le reste se règle dans la page.

## Créer, suspendre, supprimer

- « Créer un persona » : un identifiant et un rôle suffisent. Ou demandez à Bosco, et acceptez sa proposition avec « Créer ce persona ».
- « Mettre en pause » : il ne commence plus rien et refuse vos messages.
- « Supprimer ce persona » : ses conversations et son dossier sont effacés pour de bon. La page en montre la liste avant. Bosco ne se supprime pas.

## Retirer un droit donné

1. Ouvrez « Administration », puis « Droits ».
2. Trouvez la ligne, cliquez sur « Retirer ».
3. Lisez ce qui cessera de marcher, puis « Confirmer le retrait ».

Vous y voyez vos « Toujours autoriser », les droits des workflows et les boutons d’apps qui envoient sans demander.

## Enregistrer un secret

Un **secret** est un mot de passe ou une clé, chiffré dans le coffre.

1. Ouvrez « Administration », puis « Secrets ».
2. Remplissez « Nom du secret » et « Valeur », puis enregistrez.

La valeur n’est plus jamais affichée. Utilisez-la par son nom, sous la forme `{secret:nom}`. Les clés des modèles se règlent dans « Fournisseurs ».

Un persona peut aussi [vous demander un secret](answering.md#donner-un-secret). Bosco a ce droit d’origine ; pour un autre persona, cochez `request_secret`.

## Après une mise à jour

Quand une version apporte de nouveaux droits, « Aujourd’hui » le dit : « Bosco peut maintenant : … ». « Donner ces droits » les accorde, « Choisir » les précoche sans rien enregistrer, « Non merci » les écarte. Votre rôle n’est jamais changé tout seul.

Suite : [agents extérieurs et serveurs MCP](outside-agents.md).
