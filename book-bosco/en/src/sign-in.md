# Sign in with a password

This is optional. Without a password, each new browser needs [a link](devices.md). With one, your e-mail and the password are enough. Links always work.

## Turn it on

1. In a browser that is already connected, open **« Administration »**, then **« Connexion »** (sign-in).
2. Type your e-mail and a password of at least 12 characters. A sentence is fine, spaces included.
3. Click **« Activer »** (turn on).

Other browsers now show the **« Se connecter »** (sign in) screen. The e-mail is only an identifier: Bosco sends nothing to it.

If you read **« Impossible à cette adresse »** (not possible at this address), the page says why:

- It is open over plain `http`, at a public address or under a domain name: the password would travel in clear. Use an [HTTPS proxy](behind-a-proxy.md), or a private or Tailscale address.
- It is not open at Bosco’s declared address. Open it at that address. A proxy must send the `Host` and `X-Forwarded-Proto` headers, as [in the guide](behind-a-proxy.md#another-proxy).

## Sign in

1. Open Bosco’s address.
2. Type the e-mail and the password, then click **« Se connecter »** (sign in).

The browser stays signed in for 30 days. It appears in **« Appareils »** (devices), where you can disconnect it like the others.

After a mistake, the next try takes a little longer, up to four seconds. The account is never locked.

## Change the password

1. Open **« Administration »**, then **« Connexion »**.
2. Type the current password, then the new one.
3. Click **« Changer le mot de passe »** (change the password).

The other browsers are disconnected and the pending links are cancelled.

## Forgotten password

Bosco sends no recovery message. You need access to its machine.

1. On Bosco’s machine, ask for a link:

   ```sh
   ~/bosco-home/bin/current/bosco --home ~/bosco-home pair
   ```

   If Bosco listens on another address, add it with `--url`, as for [a phone](devices.md#a-phone).

2. Open this link in your browser.
3. Within ten minutes, open **« Administration »**, then **« Connexion »**, and choose a new password. The old one is not asked for, once only.

Are the ten minutes over? Ask for another link. It must be a link from the terminal. After a link made in **« Appareils »**, the old password is asked for.

## Turn it off

1. Open **« Administration »**, then **« Connexion »**.
2. Click **« Désactiver »** (turn off).
3. Type the current password if it is asked for, then click **« Oui, désactiver »** (yes, turn off).

The e-mail and the password are erased. Connected browsers stay connected; to add one, you need a link again, or your identity provider if it is on.

## Sign in with Authelia or another provider

This is optional too, with or without a password. You enter with the account you already have at an OpenID Connect provider: Authelia, Authentik, Keycloak… Only one identity can enter, yours, which you link once. Links always work.

Bosco must be open at an address where a password would be accepted, and the provider must use `https`.

### Declare Bosco in Authelia

1. In Bosco, open **« Administration »**, then **« Connexion »** (sign-in). Copy the **« Adresse de retour à déclarer chez le fournisseur »** (callback address to register at the provider).
2. Make a secret. Keep the “Random Password” for Bosco, and the “Digest” for Authelia:

   ```sh
   authelia crypto hash generate pbkdf2 --variant sha512 --random --random.length 72 --random.charset rfc3986
   ```

3. In Authelia’s configuration, add this client, with your “Digest” and your callback address:

   ```yaml
   identity_providers:
     oidc:
       clients:
         - client_id: 'bosco'
           client_name: 'Bosco'
           client_secret: '$pbkdf2-sha512$310000$…'
           authorization_policy: 'one_factor'
           require_pkce: true
           pkce_challenge_method: 'S256'
           redirect_uris:
             - 'https://bosco.example.com/api/v1/sign-in/oidc/callback'
           scopes:
             - 'openid'
           token_endpoint_auth_method: 'client_secret_basic'
   ```

4. Restart Authelia.

Use `authorization_policy: 'two_factor'` if your Authelia accounts have a second factor. Authelia asks for your consent at each sign-in; `pre_configured_consent_duration: '1 month'` lets it remember.

If Authelia has no client yet, it first needs a key and an `hmac_secret`: see [its documentation](https://www.authelia.com/configuration/identity-providers/openid-connect/provider/).

### Set it up in Bosco

1. In **« Connexion »**, type Authelia’s address, for example `https://auth.example.com`, without a slash at the end. Click **« Vérifier »** (check).
2. Type the client identifier, `bosco`, and the “Random Password”. It goes to the [secrets vault](first-start.md) and is never shown again. Paste it alone, without a space: if your terminal showed it followed by a `%`, that sign is not part of it.
3. Give a name for the button, for example “Authelia”, then click **« Enregistrer »** (save).
4. Click **« Lier mon identité »** (link my identity). Sign in at Authelia and accept.

Back in Bosco, you read **« Identité liée »** (identity linked). The sign-in screen now offers **« Se connecter avec Authelia »** (sign in with Authelia). Someone else who has an account at Authelia does not get in.

If a password is on, it is asked for to link, to change a provider already linked and to turn it off.

### With another provider

Create a “confidential” (or “web”) client there, with these settings:

| Setting | Value |
|---|---|
| Flow | authorization code (`authorization_code`) |
| PKCE | `S256` |
| Callback address | the one **« Connexion »** shows, to the letter |
| Scope | `openid` |
| Client authentication | `client_secret_basic`, or `client_secret_post` |

The provider’s address is the one it calls “issuer”. It often has a path, like `https://auth.example.com/realms/home` for Keycloak, and sometimes a slash at the end.

### If it does not work

| You read | What to do |
|---|---|
| **« Le fournisseur ne répond pas »** (the provider does not answer) | Enter with a link or the password. Check that Bosco’s machine reaches this address. If it has only just stopped, you may see the browser’s own error page instead. |
| **« ne reconnaît pas le certificat »** (does not recognise the certificate) | Add your certificate authority to those of that machine’s system. |
| **« se présente sous une autre adresse »** (calls itself by another address) | Copy the address given in the detail, final slash included. |
| **« ne reconnaît pas Bosco »** (does not recognise Bosco) | The identifier or the secret differs. Bosco takes the secret in clear, Authelia its digest. Check too that no `%` was copied at the end: zsh shows one after a text without a line break. Paste the secret again, save, then try again. |
| **« Cette identité n’est pas celle liée »** (this identity is not the one linked) | Sign out at the provider, then try again with your account. |
| **« En panne »** (broken) in **« Connexion »** | The secret cannot be read in the vault: the page says why. |

An error shown by Authelia about the callback address (`redirect_uri`) means that the one in its configuration is not exactly the one **« Connexion »** shows.

To turn it off, click **« Désactiver »** (turn off) in the same part of the page. The settings, the linked identity and the secret are erased; connected browsers stay connected.

If the secrets vault is locked at that moment, this way in closes all the same. The secret itself stays encrypted in the vault: it is no longer used, and the next provider you set up replaces it.

## Turn authentication off (dangerous)

**Whoever reaches Bosco’s address then controls it entirely.** With no link and no password, they can read your conversations and your files, use the tools and the keys you gave Bosco, create workflows and change every setting.

Only one case is sensible: something in front of Bosco already controls who gets in. For example a proxy with its own login, or a private network where you are the only person. Never do it at an address open to the Internet.

### Turn it off

Bosco’s page has no such setting: you need access to its machine.

1. Open the file `~/bosco-home/config/bosco.json`. Create it if it does not exist.
2. Add this line, and keep the others:

   ```json
   {
     "authentication": "off-anyone-can-take-control"
   }
   ```

3. Restart Bosco:

   ```sh
   systemctl --user restart bosco
   ```

Any other value stops Bosco from starting. For a single run by hand, add `--dangerously-disable-authentication` to the `serve` command instead.

A warning appears at every start in the log, in the `health` command, and at the top of every screen. It cannot be hidden.

### What still protects you

- Another website cannot act through your browser: Bosco refuses requests that come from elsewhere.
- Bosco answers only at its own addresses: the one of `--listen`, and the one of `--public-origin` if there is one. So a website cannot make its name lead to it and read your data. If you read a `403` error with the code `host`, open one of these addresses.

This stops websites only. A program, on your machine or on your network, chooses the address it announces: nothing stops it. With `--listen 0.0.0.0`, every machine that reaches yours can therefore take control, even though a browser there reads a `403` error.

### Turn it back on

1. Remove the `authentication` line from the file. Do not pass `--dangerously-disable-authentication` any more.
2. Restart Bosco, as above.

Connected devices, the e-mail, the password and the identity provider have not changed: they work again. To sign every device out before that, run `~/bosco-home/bin/current/bosco --home ~/bosco-home pair --revoke-all`. Also remove this line before going back to an older version, which would refuse the file.

Next: [connect a model](first-start.md).
