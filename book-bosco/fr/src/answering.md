# Répondre

Bosco vous demande quelque chose de quatre façons. Cette page dit où le voir, ce que vaut chaque réponse et ce qui arrive si vous ne répondez pas.

| Vous voyez | C’est | Le travail attend ? |
|---|---|---|
| Une **question** | Ce qu’il faut savoir de vous pour continuer : un texte, ou un choix | oui |
| Une **autorisation** | Votre accord pour un appel précis : envoyer, écrire, chercher | oui |
| Une **demande de secret** | Un mot de passe ou une clé à ranger dans le coffre | oui |
| Une **proposition** | Quelque chose de préparé qui n’existe pas encore : un workflow, une app, un persona | non |

## Où les trouver

**« Aujourd’hui » liste tout ce qui attend.** Commencez là.

| Demande | Où répondre | Sur Telegram |
|---|---|---|
| Question, autorisation ou secret d’une conversation | Dans la conversation. « Aujourd’hui » y mène avec « Ouvrir la conversation » | Si la conversation s’y tient. Un secret se saisit toujours dans la page |
| Question d’un workflow | « Aujourd’hui », « Voir la demande » | Si le workflow en a le droit, montré quand vous l’avez accepté |
| Autorisation d’un [agent extérieur](outside-agents.md) | « Aujourd’hui » ou la tâche | Oui, dans votre conversation privée avec le bot |
| « Envoyer ? » d’une app | La page de l’app ou « Aujourd’hui » | Non |
| Proposition | Sous le message qui l’a préparée, ou dans « Aujourd’hui » | Non. Une app proposée y est seulement annoncée, avec un lien |

## Répondre à une question

- Cliquez sur un choix, ou tapez votre réponse puis « Envoyer ».
- « Ignorer » veut dire « pas maintenant » : ni oui ni non. Bosco sait qu’il n’a pas de réponse et peut reposer la question.
- Écrire un message dans la conversation répond à sa question. Sur Telegram, c’est ainsi qu’on répond.

## Ce qui vous est demandé

**Tout passe, sauf ce qui est reconnu risqué.** Lire, chercher sur le web, écrire un fichier, créer une tâche ou un rappel : aucune question. Une commande, un outil ou une écriture est arrêté quand il relève d’une de ces catégories :

| Catégorie | Exemples |
|---|---|
| suppression | `rm`, `find -delete` |
| disques et volumes | `wipefs`, `zpool offline`, `zfs destroy` |
| services et processus (arrêt et redémarrage de la machine compris) | redémarrer un service, `kill`, `reboot`, `shutdown` |
| conteneurs | `docker rm`, `docker stop` |
| historique git | `git push --force`, `git reset --hard` |
| système et paquets | `nixos-rebuild switch`, désinstaller |
| droits des fichiers | `chmod -R`, `chown -R` |
| envoi de données | `curl -d`, `scp` vers une autre machine |
| fichiers sensibles | écrire dans `/etc`, `~/.bashrc` |
| base de données | `DROP`, `DELETE` sans `WHERE` |

Un outil d’un serveur MCP que son serveur ne déclare pas en lecture seule est arrêté aussi.

- « Toujours autoriser : suppression » vaut pour **toutes** les suppressions, par tous les personas, dans les conversations et les tâches.
- « Toujours autoriser » sur un outil d’un serveur MCP vaut pour tous ses appels, partout : tous les personas, les conversations, les tâches, et les étapes de workflow qui l’appellent, qui n’échoueront plus faute de règle.
- Une commande qui écrit dans les dossiers de Bosco (réglages, définitions des personas, données) vous interroge, sans « Toujours », sauf si le modèle « Décision » constate que vous l’aviez demandé ; les lire ne demande rien.
- Une commande qui nomme un fichier secret (clé, `.env`), ou qu’une de vos règles « demander » vise, vous interroge à chaque fois, sans « Toujours ».
- Quelques gestes sont refusés quoi que vous ayez répondu : effacer récursivement `/`, votre dossier personnel ou un dossier système, formater un disque.
- C’est un garde-fou contre l’accident, **pas un enfermement** : voir [les limites](troubleshooting.md#ce-que-la-question-ne-voit-pas).

## Répondre à une autorisation

Lisez ce que le persona veut faire, puis choisissez.

| Bouton | Effet |
|---|---|
| « Une fois » | Cet appel part. La prochaine fois, Bosco redemande. |
| « Toujours autoriser » | Il part, et Bosco enregistre une **règle** : il ne redemandera plus pour ce genre d’action. Le bouton dit lequel. Il n’est pas toujours proposé. |
| « Refuser » | Rien ne part. Vous pouvez écrire pourquoi ; le persona cherche une autre voie. |
| « Ignorer » | Rien ne part, sans que ce soit un refus. |

- Écrire « oui » n’autorise rien. Un message envoyé pendant qu’une autorisation attend la met de côté : l’appel ne part pas.
- Pour reprendre un « toujours » : [retirer un droit](personas.md#retirer-un-droit-donné).
- Si vous avez réglé un modèle pour « Décision » (« Administration », « Rôles »), il peut approuver à votre place un appel risqué que votre message demande. Il ne refuse jamais seul. S’il n’approuve pas, un modèle réglé pour « Réflexion d’arrière-plan » peut encore l’approuver une fois pendant que la question attend : « Me laisser décider » vous rend la main.

Sur Telegram, les boutons sont « Autoriser une fois », « Toujours » et « Refuser ». Un appel trop long pour un message, ou qui contient des caractères cachés, ne peut qu’être refusé de là : autorisez-le dans la page.

**Un appel resté sans réponse.** Un outil qui agit, comme un envoi de mail, peut faire son travail sans que la réponse revienne. Si le persona veut refaire le même appel dans cette conversation, Bosco vous demande, même avec « Toujours autoriser » : vérifiez d’abord que ce n’est pas déjà fait. Si Bosco s’arrête en plein appel (coupure de courant, plantage), il vous le demande encore à la reprise de la conversation, mais le persona, lui, a oublié ce tour. Si l’échec de l’appel avait déjà été noté, après un redémarrage Bosco ne s’en souvient plus.

## Répondre à un workflow

Dans « Aujourd’hui », cliquez sur « Voir la demande ».

1. Lisez les « Données de l’exécution ». Elles viennent du workflow, parfois d’un message reçu : ce n’est pas Bosco qui parle. « Les données exactes » les montre telles quelles.
2. Cliquez sur la réponse voulue.

Quand le workflow vous fait choisir dans une liste (trois devis, cinq annonces), chaque élément a son bouton « Choisir ».

| Votre geste | Suite |
|---|---|
| Une réponse, ou « Choisir » | Le workflow continue avec ce que vous avez vu |
| « Refuser », ou « Aucun » pour une liste | Il suit le chemin prévu pour un refus |
| « Ignorer », ou rien pendant 24 heures | Il suit le chemin « sans accord » ; l’exécution affiche « Sans réponse » |

Fermer la fenêtre ne répond rien.

## Répondre à « Envoyer ? »

Une app qui veut envoyer quelque chose montre d’abord la destination et le contenu entier.

- « Envoyer » envoie ce que vous lisez. Si le contenu a changé entre-temps, rien ne part et Bosco redemande.
- « Ne pas envoyer » laisse tout comme avant.
- « Ne plus demander », coché avec « Envoyer », laisse ensuite ce bouton partir sans rien montrer. À reprendre dans « Administration », « Droits ».

## Donner un secret

**Ne collez jamais un mot de passe dans un message.** Utilisez le champ « Secret demandé » : saisissez la valeur, puis « Enregistrer dans le coffre », ou « Ignorer ». Le modèle apprend seulement que le secret est enregistré, et sous quel nom.

## Répondre à une proposition

Une proposition s’affiche avec la mention « Proposition ». Lisez-la, puis cliquez sur son bouton : « Activer », « Programmer », « Enregistrer », « Approuver »… « Écarter » la refuse. Pour une tâche programmée ou un agent extérieur, « Corriger » permet de changer un détail avant d’accepter. Sinon, demandez la correction à Bosco.

- Rien n’est enregistré avant votre clic. Un message dans la conversation ne vaut pas accord.
- Vous répondez à ce que vous avez lu. Si elle a changé entre-temps, Bosco vous la remontre.
- Une proposition plus récente sur la même chose remplace l’ancienne.
- « Ne peut plus être acceptée » est suivi de la raison, par exemple une date passée. Écartez-la et redemandez.

## Si vous ne répondez pas

| Demande | Délai | Ensuite |
|---|---|---|
| Question, autorisation, secret d’une conversation | aucun | Elle attend |
| Question d’un workflow | 24 heures | Chemin « sans accord » |
| Autorisation d’un agent extérieur | 24 heures | Rien n’est accordé ; son travail continue |
| « Envoyer ? » d’une app | 24 heures | Rien ne part |
| Proposition | aucun | Elle vous attend dans « Aujourd’hui » |

La date limite est écrite sur la demande quand il y en a une.

**Quand personne n’est là**, un persona qui travaille seul (tâche, tâche programmée) ne pose pas de question. Ce qui demanderait votre accord lui est refusé, et la tâche devient « Bloquée » s’il ne peut pas finir.

## Après un redémarrage

| Demande | Ce qui reste |
|---|---|
| Question, autorisation, secret d’une conversation | Elle attend toujours, aussi sur Telegram. Si le fichier à écrire a changé depuis, Bosco redemande |
| Question d’un workflow | Elle attend toujours |
| Proposition | Elle attend toujours |
| « Envoyer ? » d’une app | Elle attend toujours. Si un fichier devait partir, déposez-le de nouveau |
| Autorisation d’un agent extérieur | Elle disparaît : son travail s’est arrêté avec Bosco. La tâche l’indique |

Suite : [tâches, tâches programmées et rappels](tasks.md).
