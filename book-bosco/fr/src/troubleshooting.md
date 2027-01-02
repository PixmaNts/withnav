# Dépannage et limites

Trouver pourquoi Bosco ne fait pas ce que vous attendez, et ce qu’il ne sait pas encore faire.

## Commencer par là

```sh
systemctl --user status bosco
journalctl --user -u bosco -n 50
~/bosco-home/bin/current/bosco --home ~/bosco-home health
```

`"status": "ok"` veut dire que Bosco va bien. Regardez aussi `pending_questions` (questions en attente), `disabled_workflows` (arrêtés après trois échecs) et `last_automatic_backup`.

## Dans le terminal

| Message | Que faire |
|---|---|
| `must contain at least 32 visible ASCII characters` | Jeton trop court : refaites la même étape et effacez l’ancienne ligne |
| `run serve first` | Ajoutez `--home ~/bosco-home`, ou démarrez Bosco une première fois |
| `is in use by another process` | Bosco tourne déjà sur ce dossier : arrêtez-le |
| `secrets vault: locked:key_missing` | [Créez le coffre](install.md#5-créer-le-coffre-des-secrets) ou remettez sa clé |
| `already exists; pass --force` | Le service est déjà écrit : ajoutez `--force` |

## Dans la page

| Vous voyez | Que faire |
|---|---|
| « Appairer ce navigateur » | [Demandez un lien](first-start.md#1-ouvrir-la-page) |
| « E-mail ou mot de passe incorrect. » | [Remplacez le mot de passe](sign-in.md#mot-de-passe-oublié) |
| « Lecture échouée » | Bosco ne répond pas : regardez s’il tourne |
| L’écran du premier lancement revient | Vérifiez « Fournisseurs », puis « Rôles » |
| « Coffre verrouillé : clé absente. » | Remettez `~/.config/bosco/vault.key` |
| « Quota du fournisseur épuisé. » | Changez de modèle, ou attendez |
| « Authentification refusée par le fournisseur. » | Remplacez la clé dans « Fournisseurs » |
| « La taille du contexte de … est inconnue » ou « trop petite » | « Indiquer cette taille », champ « Contexte » |
| « Réponse interrompue avant la fin. » | Envoyez un autre message : ce qui était reçu est gardé |

## Un workflow n’est pas parti

1. Ouvrez « Aujourd’hui » : sa proposition attend peut-être encore.
2. Sur sa page, vérifiez qu’il est « Actif », et ni en pause ni « Retiré ».
3. Vérifiez que son persona n’est pas en pause.
4. Lisez « Prochaine occurrence » et son fuseau.

## Un persona ne fait pas une tâche

Ouvrez la tâche : « Lancement automatique » dit pourquoi elle ne part pas seule, « Bloquée parce que » ce qui l’a arrêtée.

## Redémarrer

Seuls l’adresse publique et les mandataires de confiance le demandent : la page propose alors « Redémarrer Bosco ». À la main :

```sh
systemctl --user restart bosco
```

Ce qui était prévu continue, et les [questions attendent toujours](answering.md#après-un-redémarrage). Une tâche qu’un persona faisait à ce moment-là échoue et n’est pas refaite seule.

## Les textes venus de l’extérieur

**Bosco ne les examine pas encore.** Un mail, une page web ou la réponse d’un outil peut contenir des ordres qu’un modèle suivrait.

- Ne donnez que les droits utiles, surtout `bash` et les outils qui envoient.
- Lisez l’appel entier avant d’autoriser.
- Méfiez-vous d’un « Toujours autoriser » sur un outil qui envoie.

## Ce que la question ne voit pas

Bosco reconnaît un [appel risqué](answering.md#ce-qui-vous-est-demandé) à la commande écrite, pas à ce qu’elle fera.

- Le contenu d’un script ou d’un `python -c` n’est pas lu.
- Remplacer le contenu d’un fichier ne demande rien.
- Une variable qui désigne un fichier sensible n’est pas reconnue. Dans les dossiers de Bosco, seules les écritures reconnues sont arrêtées (redirection, `tee`, `cp`, `mv`, `rm`, `sed -i`) : `sqlite3`, `awk`, un script ou un autre détour passent ; c’est un garde-fou contre l’accident, pas un enfermement. Après deux `cd` passant par un de ces dossiers, une question peut être posée pour rien. Après « toujours suppression », `rm -rf "$dossier/"*` s’exécute même si la variable est vide.
- Une adresse web peut emporter des données.
- Confier un travail à un agent extérieur ne demande rien.
- `git checkout fichier` passe si le fichier a déjà été effacé.
- Chercher un mot dans un dossier (`grep`) rend aussi les lignes d’un fichier qu’une de vos règles refuse de lire.
- Lire à travers un lien qui boucle ne demande rien (la lecture échoue d’elle-même).
- À l’inverse, un texte qui cite `rm` ou `drop` peut être pris pour le geste.

## Ce que Bosco ne sait pas encore faire

| Limite | À la place |
|---|---|
| Un workflow ne continue pas après l’échec d’une étape | Séparez ce qui ne doit pas s’arrêter ensemble |
| Un workflow ne donne pas d’échéance à une tâche | Ajoutez-la avec « Modifier » |
| Seul un workflow programmé a « Lancer maintenant » | Donnez-lui un horaire, ou lancez-le par une [note](workflows.md#une-note-de-vous) |
| Une étape de décision demande un modèle « Décision » | Sans lui, demandez une condition simple |
| Une app ne surveille rien au fil de l’eau | Utilisez un [workflow programmé](workflows.md#un-horaire-répété) |
| Une app ne lit pas seule un PDF | Accordez un outil MCP qui le lit, ou donnez le CSV |
| Bosco n’additionne pas à votre place | Demandez un outil qui donne les totaux |
| Un rappel ne s’affiche que dans la page | Voir [les rappels](tasks.md#poser-un-rappel) |
| Telegram ne lit ni voix, ni vidéo, ni fichier | Passez par la page |
| Bosco n’enferme pas un agent extérieur | [Lisez avant d’en déclarer un](outside-agents.md#ce-quil-faut-savoir) |

## Après une restauration, ou avec un autre accès

- Les droits retirés depuis la sauvegarde sont revenus : [vérifiez-les](backup-update.md#restaurer-sur-la-même-machine).
- Les sauvegardes sont sur le même disque : copiez-les ailleurs, et la clé du coffre à part.
- La commande `pair` écrite dans le journal oublie `--home` : utilisez [celle du guide](first-start.md#1-ouvrir-la-page).

## Signaler un défaut

Ouvrez un ticket sur [GitHub](https://github.com/PixmaNts/withnav/issues) avec la version, le message exact et ce que vous faisiez. Ne joignez jamais une sauvegarde ni le dossier `config/` : vos clés y sont.

Suite : [Bosco sur NixOS](nixos.md).
