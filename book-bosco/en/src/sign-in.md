# Access, password, proxy

Open Bosco from a phone, with a password or at an `https` address. The first browser opens with [a link](first-start.md#1-open-the-page).

| You want to | Part |
|---|---|
| Open Bosco on your phone | [A phone](#a-phone) |
| Remove a lost device | [Disconnect a device](#disconnect-a-device) |
| Enter without asking for a link again | [Password](#turn-on-a-password), [Authelia or another](#sign-in-with-authelia-or-another-provider) |
| An address such as `https://bosco.example.com` | [HTTPS proxy](#put-bosco-behind-an-https-proxy) |

## A phone

The phone must reach the machine through a private network, for example Tailscale. In the commands, replace `100.64.0.10` with your machine’s address on that network.

1. Make Bosco listen on that address:

   ```sh
   ~/bosco-home/bin/current/bosco --home ~/bosco-home install-service --listen 100.64.0.10:8711 --force
   systemctl --user daemon-reload
   systemctl --user restart bosco
   ```

2. Pair your computer again, with the new address:

   ```sh
   ~/bosco-home/bin/current/bosco --home ~/bosco-home pair --url http://100.64.0.10:8711
   ```

3. In the page, open « Administration », then **« Appareils »** (devices).
4. Click **« Ajouter un appareil »** (add a device). A QR code appears.
5. Scan it with the phone, within five minutes.

Write the exact address, not `0.0.0.0`: the page would refuse your actions. Never open this port to the Internet. At this address, Bosco no longer receives [webhook calls](workflows.md#a-program-on-the-machine).

From now on, add `--url http://100.64.0.10:8711` to every `pair` command in this guide, except `pair --revoke-all`.

## Disconnect a device

1. Open « Administration », then « Appareils ».
2. Next to the device, click **« Déconnecter »** (disconnect), then **« Oui, déconnecter »** (yes, disconnect).

**« Déconnecter tous les autres »** (disconnect all the others) keeps only the one you are using. If you have no connected browser left, do it from the terminal:

```sh
~/bosco-home/bin/current/bosco --home ~/bosco-home pair --revoke-all
```

## Turn on a password

This is optional. Links always work.

1. In a browser that is already connected, open « Administration », then **« Connexion »** (sign-in).
2. Type your e-mail and a password of at least 12 characters. A sentence is fine, spaces included.
3. Click **« Activer »** (turn on).

The other browsers see the **« Se connecter »** (sign in) screen. The e-mail is only an identifier: Bosco sends nothing to it.

If you read **« Impossible à cette adresse »** (not possible at this address), the page says why:

- It is open over plain `http`, at a public address or under a domain name: the password would travel in clear. Use an [HTTPS proxy](#put-bosco-behind-an-https-proxy), or a private or Tailscale address.
- It is not open at Bosco’s declared address. Open it at that address. A proxy must send the `Host` and `X-Forwarded-Proto` headers, as [in the guide](#another-proxy).

### Sign in

1. Open Bosco’s address.
2. Type the e-mail and the password, then click « Se connecter ».

The browser stays connected for 30 days. It appears in « Appareils », where you can disconnect it like the others.

After a mistake, the next try takes a little longer, up to four seconds. The account is never locked.

### Change the password

1. Open « Administration », then « Connexion ».
2. Type the current password, then the new one.
3. Click **« Changer le mot de passe »** (change the password).

The other browsers are disconnected and the pending links are cancelled.

### Forgotten password

Bosco sends no recovery message. You need access to its machine.

1. On Bosco’s machine, ask for a link:

   ```sh
   ~/bosco-home/bin/current/bosco --home ~/bosco-home pair
   ```

   If Bosco listens on another address, add it with `--url`, as for [a phone](#a-phone).

2. Open this link in your browser.
3. Within ten minutes, open « Administration », then « Connexion », and choose a new password. The old one is not asked for, once only.

Are the ten minutes over? Ask for another link. It must be a link from the terminal. After a link made in « Appareils », the old password is asked for.

### Turn the password off

1. Open « Administration », then « Connexion ».
2. Click **« Désactiver »** (turn off).
3. Type the current password if it is asked for, then click **« Oui, désactiver »** (yes, turn off).

The e-mail and the password are erased. Connected browsers stay connected; to add one, you need a link again, or your identity provider if it is on.

## Sign in with Authelia or another provider

This is optional too, with or without a password. You enter with the account you already have at an OpenID Connect provider: Authelia, Authentik, Keycloak… Only one identity can enter, yours, which you link once. Links always work.

Bosco must be open at an address where a password would be accepted, and the provider must use `https`.

### Declare Bosco in Authelia

1. In Bosco, open « Administration », then « Connexion ». Copy the **« Adresse de retour à déclarer chez le fournisseur »** (callback address to register at the provider).
2. Make a secret. Keep the « Random Password » for Bosco, and the « Digest » for Authelia:

   ```sh
   authelia crypto hash generate pbkdf2 --variant sha512 --random --random.length 72 --random.charset rfc3986
   ```

3. In Authelia’s configuration, add this client, with your « Digest » and your callback address:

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

1. In « Connexion », type Authelia’s address, for example `https://auth.example.com`, without a slash at the end. Click **« Vérifier »** (check).
2. Type the client identifier, `bosco`, and the « Random Password ». It goes to the [secrets vault](install.md#6-create-the-secrets-vault) and is never shown again. Paste it alone, without a space: if your terminal showed it followed by a `%`, that sign is not part of it.
3. Give a name for the button, for example « Authelia », then click « Enregistrer ».
4. Click **« Lier mon identité »** (link my identity). Sign in at Authelia and accept.

Back in Bosco, you read **« Identité liée »** (identity linked). The sign-in screen now offers **« Se connecter avec Authelia »** (sign in with Authelia). Someone else who has an account at Authelia does not get in.

If a password is on, it is asked for to link, to change a provider already linked and to turn it off.

### With another provider

Create a “confidential” (or “web”) client there, with these settings:

| Setting | Value |
|---|---|
| Flow | authorization code (`authorization_code`) |
| PKCE | `S256` |
| Callback address | the one « Connexion » shows, to the letter |
| Scope | `openid` |
| Client authentication | `client_secret_basic`, or `client_secret_post` |

The provider’s address is the one it calls “issuer”. It often has a path, like `https://auth.example.com/realms/home` for Keycloak, and sometimes a slash at the end.

### If it does not work

| You read | What to do |
|---|---|
| **« Le fournisseur ne répond pas »** (the provider does not answer) | Enter with a link or the password. Check that Bosco’s machine reaches this address. If it has only just stopped, you may see the browser’s error page instead. |
| **« ne reconnaît pas le certificat »** (does not recognise the certificate) | Add your certificate authority to those of that machine’s system. |
| **« se présente sous une autre adresse »** (calls itself by another address) | Copy the address given in the detail, final slash included. |
| **« ne reconnaît pas Bosco »** (does not recognise Bosco) | The identifier or the secret differs. Bosco takes the secret in clear, Authelia its digest. Check too that no `%` was copied at the end: zsh shows one after a text without a line break. Paste the secret again, save, then try again. |
| **« Cette identité n’est pas celle liée »** (this identity is not the one linked) | Sign out at the provider, then try again with your account. |
| **« En panne »** (down) in « Connexion » | The secret cannot be read in the vault: the page says why. |

An error shown by Authelia about the callback address (`redirect_uri`) means that the one in its configuration is not exactly the one « Connexion » shows.

To turn it off, click « Désactiver » in the same part of the page. The settings, the linked identity and the secret are erased; connected browsers stay connected.

If the secrets vault is locked at that moment, this way in closes all the same. The secret itself stays encrypted in the vault: it is no longer used, and the next provider you set up replaces it.

## Put Bosco behind an HTTPS proxy

An HTTPS proxy receives browsers at an address such as `https://bosco.example.com` and passes them on to Bosco. Bosco stays on `127.0.0.1`: nobody reaches it without going through the proxy.

Bosco must know two things:

- its **public address**, the one you type in the browser. It accepts changes only from there;
- the address of its **trusted proxy**. It believes what this proxy says about the browser, and nobody else.

The proxy does not replace the connection: a browser still goes through [a link](first-start.md#1-open-the-page), [the password](#turn-on-a-password) or [your identity provider](#sign-in-with-authelia-or-another-provider). Even so, a proxy open to the Internet shows that screen to everyone. A private network remains safer.

### Set up the proxy

Replace `bosco.example.com` with your name, which must already lead to the proxy’s machine. These examples assume that the proxy and Bosco are on the same machine.

#### Caddy

Caddy gets the certificate by itself.

```text
bosco.example.com {
    reverse_proxy 127.0.0.1:8711
}
```

#### Nginx

Give the paths of your certificate.

```nginx
server {
    listen 443 ssl;
    server_name bosco.example.com;

    ssl_certificate     /etc/letsencrypt/live/bosco.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/bosco.example.com/privkey.pem;

    client_max_body_size 20m;

    location / {
        proxy_pass http://127.0.0.1:8711;
        proxy_set_header Host $http_host;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_set_header X-Forwarded-Proto $scheme;
    }
}
```

Without `client_max_body_size`, Nginx refuses files over 1 MB that you attach to a conversation.

#### Traefik

In a file read by the `file` provider. `websecure` is your HTTPS entry point and `letsencrypt` your certificate resolver: use your own names.

```yaml
http:
  routers:
    bosco:
      rule: "Host(`bosco.example.com`)"
      entryPoints: [websecure]
      service: bosco
      tls:
        certResolver: letsencrypt
  services:
    bosco:
      loadBalancer:
        servers:
          - url: "http://127.0.0.1:8711"
```

#### Another proxy

It must send three headers to Bosco:

- `Host`, the one the browser asked for. Without it, neither the password nor the identity provider is offered;
- `X-Forwarded-For`, the browser’s address, alone or added at the end of the list received;
- `X-Forwarded-Proto`, `https` when the browser came over HTTPS. It must replace the value the browser sent. Without it, neither the password nor the identity provider is offered.

Caddy and Traefik send them by themselves. Bosco does not read the `Forwarded` header.

The proxy must not keep answers in memory either, nor cut an answer that stays silent for 15 seconds.

#### The proxy is elsewhere

In a container or on another machine, the proxy cannot reach `127.0.0.1`. Make Bosco listen on a private address the proxy reaches, with `--listen`, and put this address in the proxy’s configuration. The trusted proxy is then the address it connects from: that of the other machine, or the range of the container network, for example `172.18.0.0/16`.

### Give the address to Bosco

1. On Bosco’s machine, write the public address and the proxy in the service:

   ```sh
   ~/bosco-home/bin/current/bosco --home ~/bosco-home install-service --public-origin https://bosco.example.com --trusted-proxy 127.0.0.1 --force
   systemctl --user daemon-reload
   systemctl --user restart bosco
   ```

2. Pair your browser at the new address:

   ```sh
   ~/bosco-home/bin/current/bosco --home ~/bosco-home pair --url https://bosco.example.com
   ```

3. Check what Bosco uses:

   ```sh
   journalctl --user -u bosco -n 20
   ```

   You must read `public address: https://bosco.example.com` and `trusted proxies: 127.0.0.1`.

An update keeps these options and the listening address, and so does `install-service --force`.

#### From the page

« Administration », « Réglages », **« Adresse publique »** (public address) sets the same thing. The page then offers **« Redémarrer Bosco »** (restart Bosco). What is written in the service wins over the page. To let the page decide again:

```sh
~/bosco-home/bin/current/bosco --home ~/bosco-home install-service --from-settings --force
systemctl --user daemon-reload
systemctl --user restart bosco
```

### What changes

- The old address, for example `http://127.0.0.1:8711`, no longer accepts changes.
- « Appareils » shows the address each browser was opened from and the last one it was seen at. Bosco keeps both addresses as long as the device is connected, so they are in the backups too.
- Bosco no longer receives [webhook calls](workflows.md#a-program-on-the-machine).

### If it does not work

**« Cette adresse n’est pas acceptée » (this address is not accepted).** The public address is not the browser’s. Compare them: `https`, the name and the port must be the same. The message gives the address received.

**You can no longer open the page.** Go back to the machine’s own address, then correct the setting:

```sh
~/bosco-home/bin/current/bosco --home ~/bosco-home install-service --listen 127.0.0.1:8711 --public-origin http://127.0.0.1:8711 --force
systemctl --user daemon-reload
systemctl --user restart bosco
~/bosco-home/bin/current/bosco --home ~/bosco-home pair
```

**The page offers neither the password nor the identity provider.** The proxy does not send `Host` or `X-Forwarded-Proto`, or the page is open over `http`. See [what it must send](#another-proxy).

**« warning: a public address is set without a trusted proxy ».** All browsers count as one in the request limit. Add `--trusted-proxy`.

**Answers arrive all at once.** A proxy keeps the answer until its end. Check that your configuration does not ignore `X-Accel-Buffering` and does not keep answers in memory.

**`install-service` answers « is left as it is ».** The service file holds lines added or changed by hand. The command changed nothing and shows them: move the file aside, then run it again with the options to keep. Your additions belong in a drop-in (`systemctl --user edit bosco`).

## Turn authentication off (dangerous)

**Whoever reaches Bosco’s address then controls it entirely.** With no link and no password, they can read your conversations and your files, use the tools and the keys you gave Bosco, create workflows and change every setting.

Only one case is sensible: something in front of Bosco already controls who gets in. For example a proxy with its own sign-in, or a private network where you are the only person. Never do it at an address open to the Internet.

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

Next: [back up, restore, update](backup-update.md).
