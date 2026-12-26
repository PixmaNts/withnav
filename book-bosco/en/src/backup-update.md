# Back up, restore, update

## Back up

Bosco backs itself up every night at 3:00 and keeps the last 7 copies. If the machine was off, it does it about a minute after it is back. Everything is in **« Administration »** (administration), **« Réglages »** (settings), **« Sauvegardes »** (backups).

**« Sauvegarder maintenant »** (back up now) makes one right away. Only the automatic copies are erased over time.

**These copies are on the same disk as Bosco.** Copy them elsewhere yourself, for example:

```sh
cp -a ~/bosco-home/backups /media/external-disk/
```

Keep three things in mind:

- A backup contains your provider keys **in plain text**. Protect it like a password.
- It also contains your e-mail and a hash of your password, if you turned it on. The password itself is not there, but whoever has this hash can try as many as they like on their own machine.
- It does not contain the vault key, `~/.config/bosco/vault.key`. Keep this file separately. Without it, your secrets cannot be read.

## Restore on the same machine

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

4. Unplug the MCP servers of the backup while you check the permissions. If `mv` answers that the file does not exist, go on.

   ```sh
   mv ~/bosco-home/config/persona-mcp.json ~/bosco-home/config/persona-mcp.off
   ```

   As soon as Bosco starts, the workflows that were active in the backup run again, with the permissions of that day. Without these servers, they cannot use their tools. Telegram, your model, the HTTP sources and the `bash` and `fetch` tools stay active.

5. Start, then pair your browser. The restore disconnected all devices and cancelled the pending links. If `pair` answers that the first start is not finished, wait a few seconds and run it again. If you open Bosco at another address than `http://127.0.0.1:8711`, add it with `--url`:

   ```sh
   systemctl --user start bosco
   ~/bosco-home/bin/current/bosco --home ~/bosco-home pair
   ```

6. In **« Administration »**, **« Droits »** (permissions), remove again the permissions you had removed since the backup. They have come back. Do not change **« Serveurs MCP »** (MCP servers) for now.
7. Plug the MCP servers back in. If `mv` answers that the file does not exist, the backup had none:

   ```sh
   mv ~/bosco-home/config/persona-mcp.off ~/bosco-home/config/persona-mcp.json && systemctl --user restart bosco
   ```

If the password was on, it still works, as it was on the day of the backup.

Bosco does not redo what it had started. It stops the runs in progress, skips missed starts and blocks the automatic tasks still to do. An incident in **« Travail »** (work) lists them.

An HTTP source, or a workflow that reads a mailbox, may handle a second time what arrived after the backup. Pause it if that matters.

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
   tar -xzf ~/bosco-0.16.0-x86_64-unknown-linux-musl.tar.gz -C ~/bosco-restore --strip-components=1
   ~/bosco-restore/bosco restore BACKUP_PATH --home ~/bosco-home
   ```

3. Resume the installation at step 3, without the first command, which creates `~/bosco-home`.
4. At step 6, instead of creating a vault, put back your copy of the key:

   ```sh
   install -m 600 KEY_PATH ~/.config/bosco/vault.key
   ```

5. Before step 7, which starts Bosco, unplug the MCP servers as in step 4 [above](#restore-on-the-same-machine).
6. Finish the installation, then [pair your browser](devices.md#the-first-browser): the restore disconnected all devices.
7. Check the permissions, then plug the MCP servers back in, as in steps 6 and 7 above.

## Update

1. Open **« Administration »**, then **« Mises à jour »** (updates).
2. Read what is new.
3. Make a [backup](#back-up): an old version cannot open a database that a new one has updated.
4. Click the **« Installer »** (install) button followed by the version number.

Bosco checks the signature, restarts and reloads the page. If the new version does not answer, it puts the old one back.

If the machine lost power during the installation and Bosco no longer starts, put the old version back yourself. `ls ~/bosco-home/bin` lists the versions present. Replace `OLD_VERSION` with the previous one:

```sh
ln -sfn OLD_VERSION ~/bosco-home/bin/current && systemctl --user restart bosco
```

If the old version refuses the database, because the new one has already updated it, [restore](#restore-on-the-same-machine) a backup made before the installation. What happened since is lost.

The page looks for a new version once a day and never installs anything without you. Updates are offered only if Bosco runs as a [service](install.md#4-prepare-the-service).

Next: [known limits](known-limits.md).
