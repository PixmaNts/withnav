# Sauvegarder, restaurer, mettre à jour

## Sauvegarder

L’assistant se sauvegarde seul chaque nuit à 3 h et garde les 7 dernières copies. Si la machine était éteinte, il le fait environ une minute après son retour. Tout est dans « Administration », « Réglages », « Sauvegarde ».

« Sauvegarder maintenant » en fait une tout de suite. Seules les copies automatiques sont effacées avec le temps.

**Ces copies sont sur le même disque que l’assistant.** Copiez-les ailleurs vous-même, par exemple :

```sh
cp -a ~/assistant-home/backups /media/disque-externe/
```

Gardez trois choses en tête :

- Une sauvegarde contient les clés de vos fournisseurs **en clair**. Protégez-la comme un mot de passe.
- Elle contient aussi votre e-mail et une empreinte de votre mot de passe, si vous l’avez activé. Le mot de passe n’y est pas, mais qui a cette empreinte peut en essayer autant qu’il veut chez lui.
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

4. Débranchez les serveurs MCP de la sauvegarde, le temps de vérifier les droits. Si `mv` répond que le fichier n’existe pas, continuez.

   ```sh
   mv ~/assistant-home/config/persona-mcp.json ~/assistant-home/config/persona-mcp.off
   ```

   Dès le démarrage, les workflows actifs dans la sauvegarde repartent, avec les droits de ce jour-là. Sans ces serveurs, ils ne peuvent pas se servir de leurs outils. Telegram, votre modèle, les sources HTTP et les outils `bash` et `fetch` restent actifs.

5. Démarrez, puis appairez votre navigateur. La restauration a déconnecté tous les appareils et annulé les liens en attente. Si `pair` répond que le premier démarrage n’est pas fini, attendez quelques secondes et relancez-la. Si vous ouvrez l’assistant à une autre adresse que `http://127.0.0.1:8711`, ajoutez-la avec `--url` :

   ```sh
   systemctl --user start withnav-assistant
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair
   ```

6. Dans « Administration », « Droits », retirez de nouveau les droits que vous aviez retirés depuis la sauvegarde. Ils sont revenus. Ne modifiez pas « Serveurs MCP » pour l’instant.
7. Rebranchez les serveurs MCP. Si `mv` répond que le fichier n’existe pas, la sauvegarde n’en avait aucun :

   ```sh
   mv ~/assistant-home/config/persona-mcp.off ~/assistant-home/config/persona-mcp.json && systemctl --user restart withnav-assistant
   ```

Si le mot de passe était activé, il marche encore, tel qu’il était le jour de la sauvegarde.

L’assistant ne refait pas ce qu’il avait commencé. Il arrête les exécutions en cours, saute les départs manqués et bloque les tâches automatiques à faire. Un incident dans « Travail » en donne la liste.

Une source HTTP ou un workflow qui lit une messagerie peut traiter une seconde fois ce qui est arrivé après la sauvegarde. Mettez-le en pause si cela compte.

Gardez `~/assistant-before` jusqu’à ce que tout marche. Ne faites jamais tourner les deux dossiers à la fois.

## Restaurer sur une nouvelle machine

1. Arrêtez l’assistant de l’ancienne machine, si elle marche encore : les deux répondraient au même bot Telegram. Puis téléchargez et vérifiez l’archive, étapes 1 et 2 de l’[installation](install.md).
2. Décompressez-la dans un dossier provisoire et restaurez. Remplacez `CHEMIN` par le dossier de la sauvegarde :

   ```sh
   mkdir ~/assistant-restore
   tar -xzf ~/assistant-0.11.1-x86_64-unknown-linux-musl.tar.gz -C ~/assistant-restore --strip-components=1
   ~/assistant-restore/assistant restore CHEMIN --home ~/assistant-home
   ```

3. Reprenez l’installation à l’étape 3, sans la première commande, qui crée `~/assistant-home`.
4. À l’étape 6, au lieu de créer un coffre, remettez votre copie de la clé :

   ```sh
   install -m 600 CHEMIN_DE_LA_CLE ~/.config/withnav-assistant/vault.key
   ```

5. Avant l’étape 7, qui démarre l’assistant, débranchez les serveurs MCP comme à l’étape 4 [ci-dessus](#restaurer-sur-la-même-machine).
6. Finissez l’installation, puis [appairez votre navigateur](devices.md#le-premier-navigateur) : la restauration a déconnecté tous les appareils.
7. Vérifiez les droits, puis rebranchez les serveurs MCP, comme aux étapes 6 et 7 ci-dessus.

## Mettre à jour

1. Ouvrez « Administration », puis « Mises à jour ».
2. Lisez les nouveautés.
3. Cliquez sur le bouton « Installer » suivi du numéro de version.

L’assistant vérifie la signature, redémarre et recharge la page. Si la nouvelle version ne répond pas, il remet l’ancienne.

La page cherche une nouvelle version une fois par jour et n’installe jamais rien sans vous. Les mises à jour ne sont proposées que si l’assistant tourne comme [service](install.md#4-préparer-le-service).

Suite : [limites connues](known-limits.md).
