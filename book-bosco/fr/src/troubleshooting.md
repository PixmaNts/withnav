# Résoudre un problème

## Commencer par là

Regardez si Bosco tourne et ce qu’il dit :

```sh
systemctl --user status bosco
journalctl --user -u bosco -n 50
```

Puis demandez-lui son état :

```sh
~/bosco-home/bin/current/bosco --home ~/bosco-home health
```

`"status": "ok"` veut dire que sa base de données est saine. Cherchez aussi `pending_cards` (cartes à décider), `disabled_workflows` (arrêtés après trois échecs) et `last_automatic_backup`.

## Dans le terminal

| Message | Cause et solution |
|---|---|
| `BOSCO_TOKEN must be set before serving` | Il manque le jeton du serveur : [étape 5](install.md#5-créer-le-jeton-du-serveur). |
| `must contain at least 32 visible ASCII characters` | Le jeton est trop court. Créez-en un avec la même étape, et effacez l’ancienne ligne. |
| `run serve first` | Il manque `--home ~/bosco-home`, ou Bosco n’a jamais démarré. |
| `is in use by another process` | Bosco tourne déjà sur ce dossier. Arrêtez-le d’abord. |
| `secrets vault: locked:key_missing` | Le coffre n’existe pas encore ou sa clé manque : [étape 6](install.md#6-créer-le-coffre-des-secrets). Le reste marche. |
| `the disk that holds … is full` | Le disque est plein. Libérez de la place : Bosco démarre de lui-même dans les cinq minutes. Pour ne pas attendre, redémarrez-le. |
| `already exists; pass --force` | Le service est déjà écrit. Ajoutez `--force` pour le remplacer. |

## Dans la page

| Ce que vous voyez | Cause et solution |
|---|---|
| « Appairer ce navigateur » | La connexion a expiré ou a été retirée. [Demandez un lien](devices.md#le-premier-navigateur). |
| « E-mail ou mot de passe incorrect. » | Réessayez, ou [remplacez le mot de passe](sign-in.md#mot-de-passe-oublié). |
| « Lecture échouée », ou un encadré rouge avec « Réessayer » | Bosco ne répond pas. Regardez s’il tourne. |
| L’écran du premier lancement revient | Le modèle par défaut n’est plus utilisable. Vérifiez « Fournisseurs », puis « Rôles ». |
| « Coffre verrouillé : clé absente. » | Remettez `~/.config/bosco/vault.key`, ou créez le coffre. |
| Une phrase commence par « Quota du fournisseur épuisé. » | Changez de modèle, ou attendez le renouvellement de votre quota. |
| Une phrase commence par « Authentification refusée par le fournisseur. » | Remplacez la clé dans « Fournisseurs ». |
| Une phrase contient « le disque de Bosco est plein » | Rien ne peut être enregistré. Libérez de la place sur la machine, puis réessayez. |
| « La taille du contexte de … est inconnue » ou « trop petite » | Cliquez sur « Indiquer cette taille » et remplissez le champ « Contexte ». [Où la trouver](first-start.md#2--choisissez-un-modèle-). |
| « Réponse interrompue avant la fin. » | Vous l’avez arrêtée, ou Bosco s’est arrêté. Ce qui était reçu est gardé. Envoyez un autre message pour continuer. |

## Un workflow n’est pas parti

1. Ouvrez sa page dans « Workflows ».
2. Vérifiez qu’il est « Actif », et ni en pause ni « Retiré ».
3. Vérifiez que son persona n’est pas en pause.
4. Cliquez sur la première étape du dessin et lisez la prochaine occurrence et son fuseau.
5. S’il est absent de la liste, sa carte a peut-être expiré. Refaites la demande.

## Un persona ne fait pas une tâche

Ouvrez la tâche. La ligne « Lancement automatique » dit pourquoi elle ne part pas seule. « Bloquée parce que » dit ce qui l’a arrêtée.

## Redémarrer

Seuls l’adresse publique, les mandataires de confiance et le canal Telegram demandent un redémarrage. La page propose alors « Redémarrer Bosco » : elle dit quelles réponses sont en cours, propose d’attendre ou de redémarrer quand même, puis revient d’elle-même. Sous Windows, arrêtez Bosco puis relancez-le. À la main, avec le service systemd :

```sh
systemctl --user restart bosco
```

Ce qui était prévu continue. Une tâche qu’un persona faisait à ce moment-là échoue et n’est pas refaite toute seule.

## Signaler un défaut

Ouvrez un ticket sur [GitHub](https://github.com/PixmaNts/withnav/issues) avec la version, le message exact et ce que vous faisiez. Ne joignez jamais une sauvegarde ni le contenu de `config/` : vos clés y sont.
