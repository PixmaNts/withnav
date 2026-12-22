# Back up, restore, update

## Back up

The assistant backs itself up every night at 3:00 and keeps the last 7 copies. If the machine was off, it does it about a minute after it is back. Everything is in **« Administration »** (administration), **« Réglages »** (settings), **« Sauvegarde »** (backup).

**« Sauvegarder maintenant »** (back up now) makes one right away. Only the automatic copies are erased over time.

**These copies are on the same disk as the assistant.** Copy them elsewhere yourself, for example:

```sh
cp -a ~/assistant-home/backups /media/external-disk/
```

Keep two things in mind:

- A backup contains your provider keys **in plain text**. Protect it like a password.
- It does not contain the vault key, `~/.config/withnav-assistant/vault.key`. Keep this file separately. Without it, your secrets cannot be read.

## Restore on the same machine

1. Stop the assistant and set the current folder aside:

   ```sh
   systemctl --user stop withnav-assistant
   mv -T ~/assistant-home ~/assistant-before && ls ~/assistant-before/backups
   ```

   If `mv` answers that the folder is not empty, an earlier restore is still there. Stop, give `~/assistant-before` another name, then start again.

2. Restore the copy you chose. Replace `NAME` with a name from the list:

   ```sh
   ~/assistant-before/bin/current/assistant restore ~/assistant-before/backups/NAME --home ~/assistant-home
   ```

3. Put the program back:

   ```sh
   mv ~/assistant-before/bin ~/assistant-home/bin
   ```

4. Disconnect all browsers:

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair --revoke-all
   ```

   **Do not skip this step.** The backup also contains the list of browsers. A device disconnected since then would be accepted again.

5. Unplug the MCP servers of the backup while you check the permissions. If `mv` answers that the file does not exist, there are none: go on, and skip step 8.

   ```sh
   mv ~/assistant-home/config/persona-mcp.json ~/assistant-home/config/persona-mcp.off
   ```

   As soon as the assistant starts, the workflows that were active in the backup run again, with the permissions of that day. Without these servers, they cannot use their tools. Telegram, your model, the HTTP sources and the `bash` and `fetch` tools stay active.

6. Start, then pair your browser:

   ```sh
   systemctl --user start withnav-assistant
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair
   ```

7. In **« Administration »**, **« Droits »** (permissions), remove again the permissions you had removed since the backup. They have come back. Do not change **« Serveurs MCP »** (MCP servers) for now.
8. If you unplugged them in step 5, plug the MCP servers back in:

   ```sh
   mv ~/assistant-home/config/persona-mcp.off ~/assistant-home/config/persona-mcp.json
   systemctl --user restart withnav-assistant
   ```

The assistant does not redo what it had started. It stops the runs in progress, skips missed starts and blocks the automatic tasks still to do. An incident in **« Travail »** (work) lists them.

An HTTP source, or a workflow that reads a mailbox, may handle a second time what arrived after the backup. Pause it if that matters.

Keep `~/assistant-before` until everything works. Never run both folders at the same time.

## Restore on a new machine

1. Stop the assistant of the old machine, if it still works: both would answer the same Telegram bot. Then download and check the archive, steps 1 and 2 of the [installation](install.md).
2. Unpack it into a temporary folder and restore. Replace `BACKUP_PATH` with the folder of the backup:

   ```sh
   mkdir ~/assistant-restore
   tar -xzf ~/assistant-0.11.0-x86_64-unknown-linux-musl.tar.gz -C ~/assistant-restore --strip-components=1
   ~/assistant-restore/assistant restore BACKUP_PATH --home ~/assistant-home
   ```

3. Resume the installation at step 3, without the first command, which creates `~/assistant-home`.
4. At step 6, instead of creating a vault, put back your copy of the key:

   ```sh
   install -m 600 KEY_PATH ~/.config/withnav-assistant/vault.key
   ```

5. Before step 7, which starts the assistant, disconnect the old browsers, then unplug the MCP servers as in step 5 [above](#restore-on-the-same-machine):

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair --revoke-all
   ```

6. Finish the installation, then [pair your browser](devices.md#the-first-browser).
7. Check the permissions, then plug the MCP servers back in if you unplugged them, as in steps 7 and 8 above.

## Update

1. Open **« Administration »**, then **« Mises à jour »** (updates).
2. Read what is new.
3. Click the **« Installer »** (install) button followed by the version number.

The assistant checks the signature, restarts and reloads the page. If the new version does not answer, it puts the old one back.

The page looks for a new version once a day and never installs anything without you. Updates are offered only if the assistant runs as a [service](install.md#4-prepare-the-service).

Next: [known limits](known-limits.md).
