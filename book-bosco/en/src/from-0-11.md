# Coming from 0.11

Version 0.11 was called “Assistant”. It does not see 0.12 in **« Mises à jour »** (updates): you install it once by hand. Your conversations, tasks, workflows and secrets stay the same.

The commands are for `x86_64`. On `aarch64`, replace this word in the file names. If `mv` answers that the folder is not empty, stop: nothing must get mixed.

## You followed this guide

Your folder is `~/assistant-home`. It keeps this name.

1. Stop the old service:

   ```sh
   systemctl --user stop withnav-assistant
   ```

2. Back up. The last command shows your version: note it.

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home backup ~/assistant-before-bosco
   cp ~/.config/systemd/user/withnav-assistant.service ~/assistant-before-bosco.service
   readlink ~/assistant-home/bin/current
   ```

3. Download 0.12 and check its signature. If the check fails, stop and start the old service again with `systemctl --user start withnav-assistant`.

   ```sh
   cd ~
   curl -LO https://github.com/PixmaNts/withnav/releases/download/v0.12.0/bosco-0.12.0-x86_64-unknown-linux-musl.tar.gz
   curl -LO https://github.com/PixmaNts/withnav/releases/download/v0.12.0/bosco-0.12.0-x86_64-unknown-linux-musl.tar.gz.minisig
   minisign -Vm bosco-0.12.0-x86_64-unknown-linux-musl.tar.gz -P RWSZh+WDP4xWzggxBg2MWicj0UsxCu0Y8QCN9JvK7YMpPq2rZW6Azih1
   ```

4. Unpack it and point `bin/current` to it:

   ```sh
   mkdir -p ~/assistant-home/bin/0.12.0
   tar -xzf bosco-0.12.0-x86_64-unknown-linux-musl.tar.gz -C ~/assistant-home/bin/0.12.0 --strip-components=1
   ln -sfn 0.12.0 ~/assistant-home/bin/current
   ```

5. Move the vault key, the service's variables and its credentials, then rename the variables. If you set `XDG_CONFIG_HOME`, replace `~/.config` with its value.

   ```sh
   mv -T ~/.config/withnav-assistant ~/.config/bosco
   sed -i -E 's/^(# *)?ASSISTANT_(HOME|TOKEN|TELEGRAM_BOT_TOKEN|VAULT_KEY_FILE|LOG|TELEGRAM_API)=/\1BOSCO_\2=/' ~/.config/bosco/env
   ```

6. Install the new service. It takes over the listen address, the public address and the proxies of the old one. Do not use the list of steps it prints yet: the next ones replace it.

   ```sh
   ~/assistant-home/bin/current/bosco --home ~/assistant-home install-service
   ```

7. Remove the old service:

   ```sh
   systemctl --user disable --now withnav-assistant
   rm ~/.config/systemd/user/withnav-assistant.service
   systemctl --user daemon-reload
   ```

8. Start, then check. You must read `Bosco listening on`. Open the page: your browsers are still connected.

   ```sh
   systemctl --user enable --now bosco
   journalctl --user -u bosco -n 20
   ```

At the first start, `config/assistant.json` is renamed `bosco.json`. Keep `~/assistant-before-bosco` until everything works.

## Without `--home`

If you run the program without `--home`, its folders change name. `bosco` refuses to start until the old ones are moved.

1. Stop the old program, then back up. Replace `PROGRAM_PATH` with the folder it is in:

   ```sh
   PROGRAM_PATH/assistant backup ~/assistant-before-bosco
   ```

2. Download 0.12 and check its signature, as in step 3 above, then unpack it:

   ```sh
   mkdir -p ~/bosco-0.12.0
   tar -xzf bosco-0.12.0-x86_64-unknown-linux-musl.tar.gz -C ~/bosco-0.12.0 --strip-components=1
   ```

3. Move the folders, in this order. Skip a line if `mv` answers that the file does not exist. If it is the first one, create the folder with `mkdir -p -m 700 ~/.config/bosco`.

   ```sh
   mv -T ~/.config/withnav-assistant ~/.config/bosco   # the vault key
   mv -T ~/.config/assistant ~/.config/bosco/config
   mv -T ~/.local/share/assistant ~/.local/share/bosco
   mv -T ~/.local/share/assistant-backups ~/.local/share/bosco-backups
   mv -T ~/.assistant ~/.bosco
   ```

4. Rename your `ASSISTANT_` variables to `BOSCO_`, where you set them. If there is a file `~/.config/bosco/env`:

   ```sh
   sed -i -E 's/^(# *)?ASSISTANT_(HOME|TOKEN|TELEGRAM_BOT_TOKEN|VAULT_KEY_FILE|LOG|TELEGRAM_API)=/\1BOSCO_\2=/' ~/.config/bosco/env
   ```

5. Check, then start `bosco serve` as you started the old program:

   ```sh
   ~/bosco-0.12.0/bosco health
   ```

## Go back to 0.11

You go back with the backup made before: **what happened since is lost**. The restore has its [usual effects](backup-update.md#restore-on-the-same-machine): devices are signed out and missed starts are skipped.

1. Remove the Bosco service and give the service's folder its old name back:

   ```sh
   systemctl --user disable --now bosco
   rm ~/.config/systemd/user/bosco.service
   mv -T ~/.config/bosco ~/.config/withnav-assistant
   sed -i -E 's/^(# *)?BOSCO_(HOME|TOKEN|TELEGRAM_BOT_TOKEN|VAULT_KEY_FILE|LOG|TELEGRAM_API)=/\1ASSISTANT_\2=/' ~/.config/withnav-assistant/env
   ```

2. Set the Bosco folder aside and restore with the old program. Replace `0.11.1` with the version you noted:

   ```sh
   mv -T ~/assistant-home ~/bosco-aside
   ~/bosco-aside/bin/0.11.1/assistant restore ~/assistant-before-bosco --home ~/assistant-home
   mv ~/bosco-aside/bin ~/assistant-home/bin
   ln -sfn 0.11.1 ~/assistant-home/bin/current
   ```

3. Put the old service back, start it and pair your browser:

   ```sh
   cp ~/assistant-before-bosco.service ~/.config/systemd/user/withnav-assistant.service
   systemctl --user daemon-reload
   systemctl --user enable --now withnav-assistant
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair
   ```

Without `--home`, restore the same way into `~/assistant-home` with `PROGRAM_PATH/assistant`, then always run the old program with `--home ~/assistant-home`.

Next: [open Bosco in a browser](devices.md).
