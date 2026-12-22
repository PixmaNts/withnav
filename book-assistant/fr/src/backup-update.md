# Sauvegarder, restaurer, mettre à jour

## Sauvegarder

L’assistant se sauvegarde seul chaque nuit à 3 h et garde les 7 dernières copies. Si la machine était éteinte, il le fait environ une minute après son retour. Tout est dans « Administration », « Réglages », « Sauvegarde ».

« Sauvegarder maintenant » en fait une tout de suite. Seules les copies automatiques sont effacées avec le temps.

**Ces copies sont sur le même disque que l’assistant.** Copiez-les ailleurs vous-même, par exemple :

```sh
cp -a ~/assistant-home/backups /media/disque-externe/
```

Gardez deux choses en tête :

- Une sauvegarde contient les clés de vos fournisseurs **en clair**. Protégez-la comme un mot de passe.
- Elle ne contient pas la clé du coffre, `~/.config/withnav-assistant/vault.key`. Gardez ce fichier à part. Sans lui, vos secrets sont illisibles.

## Restaurer sur la même machine

1. Arrêtez l’assistant et mettez le dossier actuel de côté :

   ```sh
   systemctl --user stop withnav-assistant
   mv -T ~/assistant-home ~/assistant-before && ls ~/assistant-before/backups
   ```

   Si `mv` répond que le dossier n’est pas vide, il reste une restauration précédente. Arrêtez-vous, donnez un autre nom à `~/assistant-before`, puis recommencez.

2. Restaurez la copie choisie. Remplacez `NOM` par un nom de la liste :

   ```sh
   ~/assistant-before/bin/current/assistant restore ~/assistant-before/backups/NOM --home ~/assistant-home
   ```

3. Remettez le programme en place :

   ```sh
   mv ~/assistant-before/bin ~/assistant-home/bin
   ```

4. Déconnectez tous les navigateurs :

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair --revoke-all
   ```

   **Ne sautez pas cette étape.** La sauvegarde contient aussi la liste des navigateurs. Un appareil déconnecté depuis serait accepté à nouveau.

5. Débranchez les serveurs MCP de la sauvegarde, le temps de vérifier les droits. Si `mv` répond que le fichier n’existe pas, il n’y en a aucun : continuez, et sautez l’étape 8.

   ```sh
   mv ~/assistant-home/config/persona-mcp.json ~/assistant-home/config/persona-mcp.off
   ```

   Dès le démarrage, les workflows actifs dans la sauvegarde repartent, avec les droits de ce jour-là. Sans ces serveurs, ils ne peuvent pas se servir de leurs outils. Telegram, votre modèle, les sources HTTP et les outils `bash` et `fetch` restent actifs.

6. Démarrez, puis appairez votre navigateur :

   ```sh
   systemctl --user start withnav-assistant
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair
   ```

7. Dans « Administration », « Droits », retirez de nouveau les droits que vous aviez retirés depuis la sauvegarde. Ils sont revenus. Ne modifiez pas « Serveurs MCP » pour l’instant.
8. Si vous les avez débranchés à l’étape 5, rebranchez les serveurs MCP :

   ```sh
   mv ~/assistant-home/config/persona-mcp.off ~/assistant-home/config/persona-mcp.json
   systemctl --user restart withnav-assistant
   ```

L’assistant ne refait pas ce qu’il avait commencé. Il arrête les exécutions en cours, saute les départs manqués et bloque les tâches automatiques à faire. Un incident dans « Travail » en donne la liste.

Une source HTTP ou un workflow qui lit une messagerie peut traiter une seconde fois ce qui est arrivé après la sauvegarde. Mettez-le en pause si cela compte.

Gardez `~/assistant-before` jusqu’à ce que tout marche. Ne faites jamais tourner les deux dossiers à la fois.

## Restaurer sur une nouvelle machine

1. Arrêtez l’assistant de l’ancienne machine, si elle marche encore : les deux répondraient au même bot Telegram. Puis téléchargez et vérifiez l’archive, étapes 1 et 2 de l’[installation](install.md).
2. Décompressez-la dans un dossier provisoire et restaurez. Remplacez `CHEMIN` par le dossier de la sauvegarde :

   ```sh
   mkdir ~/assistant-restore
   tar -xzf ~/assistant-0.11.0-x86_64-unknown-linux-musl.tar.gz -C ~/assistant-restore --strip-components=1
   ~/assistant-restore/assistant restore CHEMIN --home ~/assistant-home
   ```

3. Reprenez l’installation à l’étape 3, sans la première commande, qui crée `~/assistant-home`.
4. À l’étape 6, au lieu de créer un coffre, remettez votre copie de la clé :

   ```sh
   install -m 600 CHEMIN_DE_LA_CLE ~/.config/withnav-assistant/vault.key
   ```

5. Avant l’étape 7, qui démarre l’assistant, déconnectez les anciens navigateurs, puis débranchez les serveurs MCP comme à l’étape 5 [ci-dessus](#restaurer-sur-la-même-machine) :

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair --revoke-all
   ```

6. Finissez l’installation, puis [appairez votre navigateur](devices.md#le-premier-navigateur).
7. Vérifiez les droits, puis rebranchez les serveurs MCP si vous les avez débranchés, comme aux étapes 7 et 8 ci-dessus.

## Mettre à jour

1. Ouvrez « Administration », puis « Mises à jour ».
2. Lisez les nouveautés.
3. Cliquez sur le bouton « Installer » suivi du numéro de version.

L’assistant vérifie la signature, redémarre et recharge la page. Si la nouvelle version ne répond pas, il remet l’ancienne.

La page cherche une nouvelle version une fois par jour et n’installe jamais rien sans vous. Les mises à jour ne sont proposées que si l’assistant tourne comme [service](install.md#4-préparer-le-service).

Suite : [limites connues](known-limits.md).
