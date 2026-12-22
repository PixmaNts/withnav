# Sign in with a password

This is optional. Without a password, each new browser needs [a link](devices.md). With one, your e-mail and the password are enough. Links always work.

## Turn it on

1. In a browser that is already connected, open **« Administration »**, then **« Connexion »** (sign-in).
2. Type your e-mail and a password of at least 12 characters. A sentence is fine, spaces included.
3. Click **« Activer »** (turn on).

Other browsers now show the **« Se connecter »** (sign in) screen. The e-mail is only an identifier: the assistant sends nothing to it.

If you read **« Impossible à cette adresse »** (not possible at this address), the page says why:

- It is open over plain `http`, at a public address or under a domain name: the password would travel in clear. Use an [HTTPS proxy](behind-a-proxy.md), or a private or Tailscale address.
- It is not open at the assistant’s declared address. Open it at that address. A proxy must send the `Host` and `X-Forwarded-Proto` headers, as [in the guide](behind-a-proxy.md#another-proxy).

## Sign in

1. Open the assistant’s address.
2. Type the e-mail and the password, then click **« Se connecter »** (sign in).

The browser stays signed in for 30 days. It appears in **« Appareils »** (devices), where you can disconnect it like the others.

After a mistake, the next try takes a little longer, up to four seconds. The account is never locked.

## Change the password

1. Open **« Administration »**, then **« Connexion »**.
2. Type the current password, then the new one.
3. Click **« Changer le mot de passe »** (change the password).

The other browsers are disconnected and the pending links are cancelled.

## Forgotten password

The assistant sends no recovery message. You need access to its machine.

1. On the assistant’s machine, ask for a link:

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair
   ```

   If the assistant listens on another address, add it with `--url`, as for [a phone](devices.md#a-phone).

2. Open this link in your browser.
3. Within ten minutes, open **« Administration »**, then **« Connexion »**, and choose a new password. The old one is not asked for, once only.

Are the ten minutes over? Ask for another link. It must be a link from the terminal. After a link made in **« Appareils »**, the old password is asked for.

## Turn it off

1. Open **« Administration »**, then **« Connexion »**.
2. Click **« Désactiver »** (turn off).
3. Type the current password if it is asked for, then click **« Oui, désactiver »** (yes, turn off).

The e-mail and the password are erased. Connected browsers stay connected; to add one, you need a link again.

Next: [connect a model](first-start.md).
