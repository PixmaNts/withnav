# Open the assistant in a browser

A browser must be **paired**, that is, recognised by the assistant, before it can open it. The assistant has no password: it gives a link that works only once.

## The first browser

1. On the assistant’s machine, ask for a link:

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair
   ```

2. Copy the address shown after `open`. It looks like `http://127.0.0.1:8711/#pair=…`.
3. Open it in your browser, within five minutes.

The first-start screen appears. The browser stays signed in for 30 days.

If you read **« Appairage refusé »** (pairing refused), the link has expired or was already used. Do step 1 again. The **« Appairer ce navigateur »** (pair this browser) screen shows a command without `--home`: keep the one in this guide.

## The assistant is on a server

The address `127.0.0.1` works only on the machine itself. From your computer, the simplest way is an SSH tunnel:

```sh
ssh -L 8711:127.0.0.1:8711 you@your-server
```

Leave it open, then open the pairing link on your computer, without changing anything in it.

## A phone

The phone must reach the machine through a private network, for example Tailscale. In the commands, replace `100.64.0.10` with your machine’s address on that network.

1. Make the assistant listen on that address:

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home install-service --listen 100.64.0.10:8711 --force
   systemctl --user daemon-reload
   systemctl --user restart withnav-assistant
   ```

2. Pair your computer again, with the new address:

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair --url http://100.64.0.10:8711
   ```

3. In the page, open **« Administration »**, then **« Appareils »** (devices).
4. Click **« Ajouter un appareil »** (add a device). A QR code appears.
5. Scan it with the phone, within five minutes.

Write the exact address, not `0.0.0.0`: the page would refuse your actions. Never open this port to the Internet. At this address, the assistant no longer receives [webhook calls](triggers.md#a-program-on-the-machine).

From now on, add `--url http://100.64.0.10:8711` to every `pair` command in this guide, except `pair --revoke-all`.

### Behind an HTTPS proxy

If you already have a trusted HTTPS proxy, leave the assistant on `127.0.0.1`.

1. Open the service with `systemctl --user edit --full withnav-assistant`.
2. At the end of the `ExecStart` line, add `--public-origin https://assistant.example.com`, with your address.
3. Restart with `systemctl --user restart withnav-assistant`.
4. Give this same address to `pair`, with `--url`.

With this option, the assistant no longer receives [webhook calls](triggers.md#a-program-on-the-machine).

## Disconnect a device

1. Open **« Administration »**, then **« Appareils »**.
2. Next to the device, click **« Déconnecter »** (disconnect), then **« Oui, déconnecter »** (yes, disconnect).

**« Déconnecter tous les autres »** (disconnect all others) keeps only the one you are using. If you have no connected browser left, do it from the terminal:

```sh
~/assistant-home/bin/current/assistant --home ~/assistant-home pair --revoke-all
```

Next: [connect a model](first-start.md).
