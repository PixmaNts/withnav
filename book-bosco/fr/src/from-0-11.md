# Venir de la 0.11

La 0.11 s’appelait « Assistant ». Elle ne voit pas la 0.12 dans « Mises à jour » : il faut l’installer une fois à la main. Vos conversations, vos tâches, vos workflows et vos secrets restent les mêmes.

Les commandes sont pour `x86_64`. Sur `aarch64`, remplacez ce mot dans les noms de fichiers. Si `mv` répond que le dossier n’est pas vide, arrêtez-vous : rien ne doit être mélangé.

## Vous avez suivi ce guide

Votre dossier est `~/assistant-home`. Il garde ce nom.

1. Arrêtez l’ancien service :

   ```sh
   systemctl --user stop withnav-assistant
   ```

2. Sauvegardez. La dernière commande affiche votre version : notez-la.

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home backup ~/assistant-before-bosco
   cp ~/.config/systemd/user/withnav-assistant.service ~/assistant-before-bosco.service
   readlink ~/assistant-home/bin/current
   ```

3. Téléchargez la 0.12 et vérifiez sa signature. Si la vérification échoue, arrêtez-vous et relancez l’ancien service avec `systemctl --user start withnav-assistant`.

   ```sh
   cd ~
   curl -LO https://github.com/PixmaNts/withnav/releases/download/v0.12.0/bosco-0.12.0-x86_64-unknown-linux-musl.tar.gz
   curl -LO https://github.com/PixmaNts/withnav/releases/download/v0.12.0/bosco-0.12.0-x86_64-unknown-linux-musl.tar.gz.minisig
   minisign -Vm bosco-0.12.0-x86_64-unknown-linux-musl.tar.gz -P RWSZh+WDP4xWzggxBg2MWicj0UsxCu0Y8QCN9JvK7YMpPq2rZW6Azih1
   ```

4. Décompressez-la et faites pointer `bin/current` sur elle :

   ```sh
   mkdir -p ~/assistant-home/bin/0.12.0
   tar -xzf bosco-0.12.0-x86_64-unknown-linux-musl.tar.gz -C ~/assistant-home/bin/0.12.0 --strip-components=1
   ln -sfn 0.12.0 ~/assistant-home/bin/current
   ```

5. Déplacez la clé du coffre, les variables et les identifiants du service, puis renommez les variables. Si vous avez défini `XDG_CONFIG_HOME`, remplacez `~/.config` par sa valeur.

   ```sh
   mv -T ~/.config/withnav-assistant ~/.config/bosco
   sed -i -E 's/^(# *)?ASSISTANT_(HOME|TOKEN|TELEGRAM_BOT_TOKEN|VAULT_KEY_FILE|LOG|TELEGRAM_API)=/\1BOSCO_\2=/' ~/.config/bosco/env
   ```

6. Installez le nouveau service. Il reprend l’adresse d’écoute, l’adresse publique et les proxys de l’ancien. Ne vous servez pas encore de la liste d’étapes qu’il affiche : les suivantes la remplacent.

   ```sh
   ~/assistant-home/bin/current/bosco --home ~/assistant-home install-service
   ```

7. Retirez l’ancien service :

   ```sh
   systemctl --user disable --now withnav-assistant
   rm ~/.config/systemd/user/withnav-assistant.service
   systemctl --user daemon-reload
   ```

8. Démarrez, puis vérifiez. Vous devez lire `Bosco listening on`. Ouvrez la page : vos navigateurs sont toujours connectés.

   ```sh
   systemctl --user enable --now bosco
   journalctl --user -u bosco -n 20
   ```

Au premier démarrage, `config/assistant.json` prend le nom `bosco.json`. Gardez `~/assistant-before-bosco` jusqu’à ce que tout marche.

## Sans `--home`

Si vous lancez le programme sans `--home`, ses dossiers changent de nom. `bosco` refuse de démarrer tant que les anciens ne sont pas déplacés.

1. Arrêtez l’ancien programme, puis sauvegardez. Remplacez `CHEMIN_DU_PROGRAMME` par le dossier où il se trouve :

   ```sh
   CHEMIN_DU_PROGRAMME/assistant backup ~/assistant-before-bosco
   ```

2. Téléchargez la 0.12 et vérifiez sa signature, comme à l’étape 3 ci-dessus, puis décompressez-la :

   ```sh
   mkdir -p ~/bosco-0.12.0
   tar -xzf bosco-0.12.0-x86_64-unknown-linux-musl.tar.gz -C ~/bosco-0.12.0 --strip-components=1
   ```

3. Déplacez les dossiers, dans cet ordre. Sautez une ligne si `mv` répond que le fichier n’existe pas. Si c’est la première, créez le dossier avec `mkdir -p -m 700 ~/.config/bosco`.

   ```sh
   mv -T ~/.config/withnav-assistant ~/.config/bosco   # la clé du coffre
   mv -T ~/.config/assistant ~/.config/bosco/config
   mv -T ~/.local/share/assistant ~/.local/share/bosco
   mv -T ~/.local/share/assistant-backups ~/.local/share/bosco-backups
   mv -T ~/.assistant ~/.bosco
   ```

4. Renommez vos variables `ASSISTANT_` en `BOSCO_`, là où vous les définissez. S’il y a un fichier `~/.config/bosco/env` :

   ```sh
   sed -i -E 's/^(# *)?ASSISTANT_(HOME|TOKEN|TELEGRAM_BOT_TOKEN|VAULT_KEY_FILE|LOG|TELEGRAM_API)=/\1BOSCO_\2=/' ~/.config/bosco/env
   ```

5. Vérifiez, puis démarrez `bosco serve` comme vous démarriez l’ancien programme :

   ```sh
   ~/bosco-0.12.0/bosco health
   ```

## Revenir à la 0.11

On revient avec la sauvegarde faite avant : **ce qui s’est passé depuis est perdu**. La restauration a les mêmes effets que [d’habitude](backup-update.md#restaurer-sur-la-même-machine) : les appareils sont déconnectés et les départs manqués sautés.

1. Retirez le service de Bosco et remettez le dossier du service à son ancien nom :

   ```sh
   systemctl --user disable --now bosco
   rm ~/.config/systemd/user/bosco.service
   mv -T ~/.config/bosco ~/.config/withnav-assistant
   sed -i -E 's/^(# *)?BOSCO_(HOME|TOKEN|TELEGRAM_BOT_TOKEN|VAULT_KEY_FILE|LOG|TELEGRAM_API)=/\1ASSISTANT_\2=/' ~/.config/withnav-assistant/env
   ```

2. Mettez le dossier de Bosco de côté et restaurez avec l’ancien programme. Remplacez `0.11.1` par la version que vous avez notée :

   ```sh
   mv -T ~/assistant-home ~/bosco-aside
   ~/bosco-aside/bin/0.11.1/assistant restore ~/assistant-before-bosco --home ~/assistant-home
   mv ~/bosco-aside/bin ~/assistant-home/bin
   ln -sfn 0.11.1 ~/assistant-home/bin/current
   ```

3. Remettez l’ancien service, démarrez et appairez votre navigateur :

   ```sh
   cp ~/assistant-before-bosco.service ~/.config/systemd/user/withnav-assistant.service
   systemctl --user daemon-reload
   systemctl --user enable --now withnav-assistant
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair
   ```

Sans `--home`, restaurez de la même façon dans `~/assistant-home` avec `CHEMIN_DU_PROGRAMME/assistant`, puis lancez toujours l’ancien programme avec `--home ~/assistant-home`.

Suite : [ouvrir Bosco dans un navigateur](devices.md).
