# Back up, restore, update

Copies every night, a way back, updates you start yourself.

**Before version 1.0.0, the data of one format does not go to another.** A backup is restored only with a version of the same format. **0.16.1 reads neither the data nor the backups of 0.16.0**: see [From 0.16.0 to 0.16.1](#from-0160-to-0161).

## Back up

Bosco backs itself up every night at 3:00 and keeps the last 7 copies. If the machine was off, it does it about a minute after it is back. Everything is in « Administration », « Réglages », **« Sauvegardes »** (backups).

**« Sauvegarder maintenant »** (back up now) makes one right away. Only the automatic copies are erased over time. The time and the number kept are set in the same place.

**These copies are on the same disk as Bosco.** Copy them elsewhere yourself, for example:

```sh
cp -a ~/bosco-home/backups /media/external-disk/
```

Keep three things in mind:

- A backup contains your provider keys **in plain text**. Protect it like a password.
- It also contains your e-mail and a digest of your password, if you turned it on. The password itself is not there, but whoever has this digest can try as many as they like on their own machine.
- It does not contain the vault key, `~/.config/bosco/vault.key`. Keep this file apart. Without it, your secrets cannot be read.

## Restore on the same machine

A copy marked **« faite par une autre version, ne se restaure qu’avec elle »** (made by another version, restores only with it) asks for that version.

1. Stop Bosco and set the current folder aside:

   ```sh
   systemctl --user stop bosco
   mv -T ~/bosco-home ~/bosco-before && ls ~/bosco-before/backups
   ```

   If `mv` answers that the folder is not empty, an earlier restore is still there. Stop, give `~/bosco-before` another name, then start again.

2. Restore the copy you chose. Replace `NAME` with a name from the list:

   ```sh
   ~/bosco-before/bin/current/bosco restore ~/bosco-before/backups/NAME --home ~/bosco-home
   ```

3. Put the program back:

   ```sh
   mv ~/bosco-before/bin ~/bosco-home/bin
   ```

4. Unplug the MCP servers of the backup while you check the rights. If `mv` answers that the file does not exist, go on.

   ```sh
   mv ~/bosco-home/config/persona-mcp.json ~/bosco-home/config/persona-mcp.off
   ```

   As soon as it starts, the workflows active in the backup run again, with the rights of that day. Without these servers, they cannot use their tools. Telegram, your model, the HTTP sources and the `bash` and `fetch` tools stay active.

5. Start, then pair your browser. The restore disconnected all devices and cancelled the pending links. If `pair` answers that the first start is not finished, wait a few seconds and run it again. If you open Bosco at another address than `http://127.0.0.1:8711`, add it with `--url`:

   ```sh
   systemctl --user start bosco
   ~/bosco-home/bin/current/bosco --home ~/bosco-home pair
   ```

6. In « Administration », « Droits », remove again the rights you had removed since the backup. They have come back. Do not change « Serveurs MCP » for now.
7. Plug the MCP servers back in. If `mv` answers that the file does not exist, the backup had none:

   ```sh
   mv ~/bosco-home/config/persona-mcp.off ~/bosco-home/config/persona-mcp.json && systemctl --user restart bosco
   ```

If the password was on, it still works, as it was on the day of the backup.

Bosco does not redo what he had started. He stops the runs in progress, skips missed starts and blocks the automatic tasks still to do. An incident in « Travail » lists them.

A source, or a workflow that reads a mailbox, may handle a second time what arrived after the backup. Pause it if that matters.

Keep `~/bosco-before` until everything works. Never run both folders at the same time.

Your old backups are still in it. Before you delete it, move them:

```sh
mkdir -p -m 700 ~/bosco-home/backups
mv -n ~/bosco-before/backups/* ~/bosco-home/backups/
```

## Restore on a new machine

1. Stop Bosco of the old machine, if it still works: both would answer the same Telegram bot. Then download and check the archive, steps 1 and 2 of the [installation](install.md).
2. Unpack it into a temporary folder and restore. Replace `BACKUP_PATH` with the folder of the backup:

   ```sh
   mkdir ~/bosco-restore
   tar -xzf ~/bosco-0.16.1-x86_64-unknown-linux-musl.tar.gz -C ~/bosco-restore --strip-components=1
   ~/bosco-restore/bosco restore BACKUP_PATH --home ~/bosco-home
   ```

3. Resume the installation at step 3, without the first command, which creates `~/bosco-home`.
4. At step 6, instead of creating a vault, put back your copy of the key:

   ```sh
   install -m 600 KEY_PATH ~/.config/bosco/vault.key
   ```

5. Before step 7, which starts Bosco, unplug the MCP servers as in step 4 [above](#restore-on-the-same-machine).
6. Finish the installation, then [pair your browser](first-start.md#1-open-the-page): the restore disconnected all devices.
7. Check the rights, then plug the MCP servers back in, as in steps 6 and 7 above.

## Update

Bosco does not update itself: you replace the program. With NixOS, [follow the NixOS page](nixos.md#update).

1. Read what is new on the [releases page](https://github.com/PixmaNts/withnav/releases).
2. Make a [backup](#back-up).
3. Download the new version and check its signature. Replace `NEW_VERSION` with its number, such as the one in the release title, and set `ARCH` to your machine:

   ```sh
   cd ~
   VERSION=NEW_VERSION
   ARCH=x86_64    # or aarch64
   ARCHIVE=bosco-$VERSION-$ARCH-unknown-linux-musl.tar.gz
   curl -LO https://github.com/PixmaNts/withnav/releases/download/v$VERSION/$ARCHIVE
   curl -LO https://github.com/PixmaNts/withnav/releases/download/v$VERSION/$ARCHIVE.minisig
   minisign -Vm $ARCHIVE -P RWSZh+WDP4xWzggxBg2MWicj0UsxCu0Y8QCN9JvK7YMpPq2rZW6Azih1
   ```

   If the check fails, do not install this archive.

4. In the same terminal, unpack it beside the old one, change the link and restart:

   ```sh
   mkdir -p ~/bosco-home/bin/$VERSION
   tar -xzf $ARCHIVE -C ~/bosco-home/bin/$VERSION --strip-components=1
   ln -sfn $VERSION ~/bosco-home/bin/current && systemctl --user restart bosco
   ```

If the new version does not start, put the old one back. `ls ~/bosco-home/bin` lists the versions present. Replace `OLD_VERSION` with the previous one:

```sh
ln -sfn OLD_VERSION ~/bosco-home/bin/current && systemctl --user restart bosco
```

**If the new version keeps its data another way**, it refuses to start, without touching the database, and the journal says so (`comes from another version of Bosco`). Nothing is converted nor erased. Put the old version back, or start from an empty folder, as below.

### From 0.16.0 to 0.16.1

**0.16.1 refuses the data and the backups of 0.16.0, and leaves them as they are.** It needs a new data folder and a new configuration folder: conversations, tasks, workflows, personas, models, keys and secrets have to be set up again. The « Mises à jour » (updates) page of 0.16.0 cannot do it: 0.16.1 does not start, and 0.16.0 comes back.

After step 3 above, do this in the same terminal instead of step 4:

```sh
systemctl --user stop bosco
mv -T ~/bosco-home ~/bosco-0.16.0
mkdir -m 700 ~/bosco-home
mkdir -p ~/bosco-home/bin/$VERSION
tar -xzf $ARCHIVE -C ~/bosco-home/bin/$VERSION --strip-components=1
ln -s $VERSION ~/bosco-home/bin/current
systemctl --user start bosco
```

The service, its token and the vault key are outside this folder: they stay. Then [open the page and connect a model](first-start.md).

Keep `~/bosco-0.16.0`: only 0.16.0 reads it, and its backups. To go back to it:

```sh
systemctl --user stop bosco
mv -T ~/bosco-home ~/bosco-0.16.1
mv -T ~/bosco-0.16.0 ~/bosco-home
systemctl --user start bosco
```

Next: [troubleshooting and limits](troubleshooting.md).
