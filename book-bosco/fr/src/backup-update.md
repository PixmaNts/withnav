# Sauvegarder, restaurer, mettre à jour

Des copies chaque nuit, un retour en arrière possible, des mises à jour que vous déclenchez.

**Avant la version 1.0.0, les données d’un format ne passent pas à un autre.** Une sauvegarde ne se restaure qu’avec une version du même format. **La 0.16.1 ne lit ni les données ni les sauvegardes de la 0.16.0** : voir [De 0.16.0 à 0.16.1](#de-0160-à-0161).

## Sauvegarder

Bosco se sauvegarde seul chaque nuit à 3 h et garde les 7 dernières copies. Si la machine était éteinte, il le fait environ une minute après son retour. Tout est dans « Administration », « Réglages », « Sauvegardes ».

« Sauvegarder maintenant » en fait une tout de suite. Seules les copies automatiques sont effacées avec le temps. L’heure et le nombre gardé se règlent au même endroit.

**Ces copies sont sur le même disque que Bosco.** Copiez-les ailleurs vous-même, par exemple :

```sh
cp -a ~/bosco-home/backups /media/disque-externe/
```

Gardez trois choses en tête :

- Une sauvegarde contient les clés de vos fournisseurs **en clair**. Protégez-la comme un mot de passe.
- Elle contient aussi votre e-mail et une empreinte de votre mot de passe, si vous l’avez activé. Le mot de passe n’y est pas, mais qui a cette empreinte peut en essayer autant qu’il veut chez lui.
- Elle ne contient pas la clé du coffre, `~/.config/bosco/vault.key`. Gardez ce fichier à part. Sans lui, vos secrets sont illisibles.

## Restaurer sur la même machine

Une copie marquée « faite par une autre version, ne se restaure qu’avec elle » demande cette version-là.

1. Arrêtez Bosco et mettez le dossier actuel de côté :

   ```sh
   systemctl --user stop bosco
   mv -T ~/bosco-home ~/bosco-before && ls ~/bosco-before/backups
   ```

   Si `mv` répond que le dossier n’est pas vide, il reste une restauration précédente. Arrêtez-vous, donnez un autre nom à `~/bosco-before`, puis recommencez.

2. Restaurez la copie choisie. Remplacez `NOM` par un nom de la liste :

   ```sh
   ~/bosco-before/bin/current/bosco restore ~/bosco-before/backups/NOM --home ~/bosco-home
   ```

3. Remettez le programme en place :

   ```sh
   mv ~/bosco-before/bin ~/bosco-home/bin
   ```

4. Débranchez les serveurs MCP de la sauvegarde, le temps de vérifier les droits. Si `mv` répond que le fichier n’existe pas, continuez.

   ```sh
   mv ~/bosco-home/config/persona-mcp.json ~/bosco-home/config/persona-mcp.off
   ```

   Dès le démarrage, les workflows actifs dans la sauvegarde repartent, avec les droits de ce jour-là. Sans ces serveurs, ils ne peuvent pas se servir de leurs outils. Telegram, votre modèle, les sources HTTP et les outils `bash` et `fetch` restent actifs.

5. Démarrez, puis appairez votre navigateur. La restauration a déconnecté tous les appareils et annulé les liens en attente. Si `pair` répond que le premier démarrage n’est pas fini, attendez quelques secondes et relancez-la. Si vous ouvrez Bosco à une autre adresse que `http://127.0.0.1:8711`, ajoutez-la avec `--url` :

   ```sh
   systemctl --user start bosco
   ~/bosco-home/bin/current/bosco --home ~/bosco-home pair
   ```

6. Dans « Administration », « Droits », retirez de nouveau les droits que vous aviez retirés depuis la sauvegarde. Ils sont revenus. Ne modifiez pas « Serveurs MCP » pour l’instant.
7. Rebranchez les serveurs MCP. Si `mv` répond que le fichier n’existe pas, la sauvegarde n’en avait aucun :

   ```sh
   mv ~/bosco-home/config/persona-mcp.off ~/bosco-home/config/persona-mcp.json && systemctl --user restart bosco
   ```

Si le mot de passe était activé, il marche encore, tel qu’il était le jour de la sauvegarde.

Bosco ne refait pas ce qu’il avait commencé. Il arrête les exécutions en cours, saute les départs manqués et bloque les tâches automatiques à faire. Un incident dans « Travail » en donne la liste.

Une source HTTP ou un workflow qui lit une messagerie peut traiter une seconde fois ce qui est arrivé après la sauvegarde. Mettez-le en pause si cela compte.

Gardez `~/bosco-before` jusqu’à ce que tout marche. Ne faites jamais tourner les deux dossiers à la fois.

Vos anciennes sauvegardes y sont encore. Avant de l’effacer, déplacez-les :

```sh
mkdir -p -m 700 ~/bosco-home/backups
mv -n ~/bosco-before/backups/* ~/bosco-home/backups/
```

## Restaurer sur une nouvelle machine

1. Arrêtez Bosco de l’ancienne machine, si elle marche encore : les deux répondraient au même bot Telegram. Puis téléchargez et vérifiez l’archive, étapes 1 et 2 de l’[installation](install.md).
2. Décompressez-la dans un dossier provisoire et restaurez. Remplacez `CHEMIN` par le dossier de la sauvegarde :

   ```sh
   mkdir ~/bosco-restore
   tar -xzf ~/bosco-0.16.1-x86_64-unknown-linux-musl.tar.gz -C ~/bosco-restore --strip-components=1
   ~/bosco-restore/bosco restore CHEMIN --home ~/bosco-home
   ```

3. Reprenez l’installation à l’étape 3, sans la première commande, qui crée `~/bosco-home`.
4. À l’étape 6, au lieu de créer un coffre, remettez votre copie de la clé :

   ```sh
   install -m 600 CHEMIN_DE_LA_CLE ~/.config/bosco/vault.key
   ```

5. Avant l’étape 7, qui démarre Bosco, débranchez les serveurs MCP comme à l’étape 4 [ci-dessus](#restaurer-sur-la-même-machine).
6. Finissez l’installation, puis [appairez votre navigateur](first-start.md#1-ouvrir-la-page) : la restauration a déconnecté tous les appareils.
7. Vérifiez les droits, puis rebranchez les serveurs MCP, comme aux étapes 6 et 7 ci-dessus.

## Mettre à jour

Bosco ne se met pas à jour tout seul : vous remplacez le programme. Avec NixOS, [suivez la page NixOS](nixos.md#mettre-à-jour).

1. Lisez les nouveautés sur la [page des versions](https://github.com/PixmaNts/withnav/releases).
2. Faites une [sauvegarde](#sauvegarder).
3. Téléchargez la nouvelle version et vérifiez sa signature. Remplacez `NOUVELLE_VERSION` par son numéro, celui du titre de la publication, et réglez `ARCH` sur votre machine :

   ```sh
   cd ~
   VERSION=NOUVELLE_VERSION
   ARCH=x86_64    # ou aarch64
   ARCHIVE=bosco-$VERSION-$ARCH-unknown-linux-musl.tar.gz
   curl -LO https://github.com/PixmaNts/withnav/releases/download/v$VERSION/$ARCHIVE
   curl -LO https://github.com/PixmaNts/withnav/releases/download/v$VERSION/$ARCHIVE.minisig
   minisign -Vm $ARCHIVE -P RWSZh+WDP4xWzggxBg2MWicj0UsxCu0Y8QCN9JvK7YMpPq2rZW6Azih1
   ```

   Si la vérification échoue, n’installez pas cette archive.

4. Dans le même terminal, dépliez-la à côté de l’ancienne, changez le lien et redémarrez :

   ```sh
   mkdir -p ~/bosco-home/bin/$VERSION
   tar -xzf $ARCHIVE -C ~/bosco-home/bin/$VERSION --strip-components=1
   ln -sfn $VERSION ~/bosco-home/bin/current && systemctl --user restart bosco
   ```

Si la nouvelle version ne démarre pas, remettez l’ancienne. `ls ~/bosco-home/bin` donne les versions présentes. Remplacez `ANCIENNE_VERSION` par la précédente :

```sh
ln -sfn ANCIENNE_VERSION ~/bosco-home/bin/current && systemctl --user restart bosco
```

**Si la nouvelle version garde ses données autrement**, elle refuse de démarrer, sans toucher à la base, et le journal le dit, en anglais (`comes from another version of Bosco`). Rien n’est converti ni effacé. Remettez l’ancienne version, ou partez d’un dossier vide, comme ci-dessous.

### De 0.16.0 à 0.16.1

**La 0.16.1 refuse les données et les sauvegardes de la 0.16.0, et les laisse telles quelles.** Il lui faut un nouveau dossier de données et un nouveau dossier de configuration : conversations, tâches, workflows, personas, modèles, clés et secrets sont à refaire. La page « Mises à jour » de la 0.16.0 ne peut pas s’en charger : la 0.16.1 ne démarre pas, et la 0.16.0 revient.

Après l’étape 3 ci-dessus, faites ceci dans le même terminal, à la place de l’étape 4 :

```sh
systemctl --user stop bosco
mv -T ~/bosco-home ~/bosco-0.16.0
mkdir -m 700 ~/bosco-home
mkdir -p ~/bosco-home/bin/$VERSION
tar -xzf $ARCHIVE -C ~/bosco-home/bin/$VERSION --strip-components=1
ln -s $VERSION ~/bosco-home/bin/current
systemctl --user start bosco
```

Le service, son jeton et la clé du coffre sont hors de ce dossier : ils restent. Ensuite, [ouvrez la page et connectez un modèle](first-start.md).

Gardez `~/bosco-0.16.0` : seule la 0.16.0 le lit, et ses sauvegardes aussi. Pour y revenir :

```sh
systemctl --user stop bosco
mv -T ~/bosco-home ~/bosco-0.16.1
mv -T ~/bosco-0.16.0 ~/bosco-home
systemctl --user start bosco
```

Suite : [dépannage et limites](troubleshooting.md).
