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

## Turn authentication off (dangerous)

**Whoever reaches the assistant’s address then controls it entirely.** With no link and no password, they can read your conversations and your files, use the tools and the keys you gave the assistant, create workflows and change every setting.

Only one case is sensible: something in front of the assistant already controls who gets in. For example a proxy with its own login, or a private network where you are the only person. Never do it at an address open to the Internet.

### Turn it off

The assistant’s page has no such setting: you need access to its machine.

1. Open the file `~/assistant-home/config/assistant.json`. Create it if it does not exist.
2. Add this line, and keep the others:

   ```json
   {
     "authentication": "off-anyone-can-take-control"
   }
   ```

3. Restart the assistant:

   ```sh
   systemctl --user restart withnav-assistant
   ```

Any other value stops the assistant from starting. For a single run by hand, add `--dangerously-disable-authentication` to the `serve` command instead.

A warning appears at every start in the log, in the `health` command, and at the top of every screen. It cannot be hidden.

### What still protects you

- Another website cannot act through your browser: the assistant refuses requests that come from elsewhere.
- The assistant answers only at its own addresses: the one of `--listen`, and the one of `--public-origin` if there is one. So a website cannot make its name lead to it and read your data. If you read a `403` error with the code `host`, open one of these addresses.

This stops websites only. A program, on your machine or on your network, chooses the address it announces: nothing stops it. With `--listen 0.0.0.0`, every machine that reaches yours can therefore take control, even though a browser there reads a `403` error.

### Turn it back on

1. Remove the `authentication` line from the file. Do not pass `--dangerously-disable-authentication` any more.
2. Restart the assistant, as above.

Connected devices, the e-mail and the password have not changed: they work again. To sign every device out before that, run `~/assistant-home/bin/current/assistant --home ~/assistant-home pair --revoke-all`. Also remove this line before going back to an older version, which would refuse the file.

Next: [connect a model](first-start.md).
