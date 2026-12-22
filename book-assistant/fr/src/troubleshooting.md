# Résoudre un problème

## Commencer par là

Regardez si l’assistant tourne et ce qu’il dit :

```sh
systemctl --user status withnav-assistant
journalctl --user -u withnav-assistant -n 50
```

Puis demandez-lui son état :

```sh
~/assistant-home/bin/current/assistant --home ~/assistant-home health
```

`"status": "ok"` veut dire que sa base de données est saine. Cherchez aussi `pending_cards` (cartes à décider), `disabled_workflows` (arrêtés après trois échecs) et `last_automatic_backup`.

## Dans le terminal

| Message | Cause et solution |
|---|---|
| `ASSISTANT_TOKEN must be set before serving` | Il manque le jeton du serveur : [étape 5](install.md#5-créer-le-jeton-du-serveur). |
| `must contain at least 32 visible ASCII characters` | Le jeton est trop court. Créez-en un avec la même étape, et effacez l’ancienne ligne. |
| `run serve first` | Il manque `--home ~/assistant-home`, ou l’assistant n’a jamais démarré. |
| `is in use by another process` | L’assistant tourne déjà sur ce dossier. Arrêtez-le d’abord. |
| `secrets vault: locked:key_missing` | Le coffre n’existe pas encore ou sa clé manque : [étape 6](install.md#6-créer-le-coffre-des-secrets). Le reste marche. |
| `already exists; pass --force` | Le service est déjà écrit. Ajoutez `--force` pour le remplacer. |

## Dans la page

| Ce que vous voyez | Cause et solution |
|---|---|
| « Appairer ce navigateur » | La connexion a expiré ou a été retirée. [Demandez un lien](devices.md#le-premier-navigateur). |
| « E-mail ou mot de passe incorrect. » | Réessayez, ou [remplacez le mot de passe](sign-in.md#mot-de-passe-oublié). |
| « Lecture échouée », ou un encadré rouge avec « Réessayer » | L’assistant ne répond pas. Regardez s’il tourne. |
| L’écran du premier lancement revient | Le modèle par défaut n’est plus utilisable. Vérifiez « Fournisseurs », puis « Rôles ». |
| « Coffre verrouillé : clé absente. » | Remettez `~/.config/withnav-assistant/vault.key`, ou créez le coffre. |
| Une phrase commence par « Quota du fournisseur épuisé. » | Changez de modèle, ou attendez le renouvellement de votre quota. |
| Une phrase commence par « Authentification refusée par le fournisseur. » | Remplacez la clé dans « Fournisseurs ». |
| Un persona créé n’apparaît pas | Redémarrez l’assistant. |

## Un workflow n’est pas parti

1. Ouvrez sa page dans « Workflows ».
2. Vérifiez qu’il est « Actif », et ni en pause ni « Retiré ».
3. Vérifiez que son persona n’est pas en pause.
4. Cliquez sur la première étape du dessin et lisez la prochaine occurrence et son fuseau.
5. S’il est absent de la liste, sa carte a peut-être expiré. Refaites la demande.

## Un persona ne fait pas une tâche

Ouvrez la tâche. La ligne « Lancement automatique » dit pourquoi elle ne part pas seule. « Bloquée parce que » dit ce qui l’a arrêtée.

## Redémarrer

```sh
systemctl --user restart withnav-assistant
```

Ce qui était prévu continue. Une tâche qu’un persona faisait à ce moment-là échoue et n’est pas refaite toute seule.

## Signaler un défaut

Ouvrez un ticket sur [GitHub](https://github.com/PixmaNts/withnav/issues) avec la version, le message exact et ce que vous faisiez. Ne joignez jamais une sauvegarde ni le contenu de `config/` : vos clés y sont.
