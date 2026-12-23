# The owner can sign in at an OpenID Connect provider, off by default

Status: accepted (owner, 2026-12-22: a sign-in through OIDC, for his Authelia, optional like the
password, with the protocol left to an existing crate).

## Context

The password of [ADR 0042](0042-optional-password-login.md) is one more to keep, without a second
factor. An owner who runs an identity provider at home already has an account there, often with one.

## Decision

- **Off until the owner sets it up and links an identity** in Administration › Connexion. The settings
  alone open nothing. The single-use link always works, and so does the password when it is on.
- **The protocol is the `openidconnect` crate's** (4.1): discovery, authorization code with PKCE S256,
  `state` and `nonce`. Of the identity token it checks the signature, the issuer (`iss`), the audience
  (`aud`, no other one accepted beside this client), the expiry (`exp`) and the nonce. It checks neither
  `azp` nor `at_hash`, and requires `iat` without judging its date. The only scope is `openid`.
  This program adds the HTTP requests, through its own `reqwest`: no redirect followed, 5 seconds a
  request and 10 a step, 1 MiB an answer, HTTPS except on the loopback.
- **One identity, `iss` and `sub`**, linked by signing in once at the provider from a connected browser.
  Anyone else recognised by the provider is refused, and nothing is created. An e-mail is not looked at:
  a provider may let its users change theirs.
- **Linking, changing the settings of a linked provider and turning it off ask for what changing the
  password asks for**: the current password when one is on, or the ten minutes of a link of the command
  line, once. The proof is given before leaving for the provider and checked again in the transaction that
  links. Linking another identity disconnects the other browsers and cancels the pending links, as a
  changed password does. Another address or client drops the identity: `sub` means someone else there.
- **What goes to the provider is remembered by the server**: `state`, `nonce`, PKCE verifier, purpose and
  what a link was decided on. It serves once, for ten minutes, only in the browser that started it. A
  try from another browser spends nothing. 4,096 are held at most; past that, the address that has the
  most loses its oldest, and a link goes last.
- **A cookie of its own ties that request to the browser.** The provider's redirect is a navigation from
  another site, so the browser does not send the `SameSite=Strict` session with it. This cookie is
  `SameSite=Lax`, `HttpOnly`, `Secure` over HTTPS, limited to the callback's path, and means nothing
  without the request the server remembers. It is not cleared at the end, but ends with the ten minutes: the
  answer of one tab would otherwise clear the cookie of a request started since in another. The callback
  must also come to the address the request was made for, as safe as for a password; anywhere else it is an
  unknown path and spends nothing. The session cookie stays `Strict`: a browser takes one set by
  such an answer, and the page it lands on asks with it.
- **The callback always answers `303` to `/#oidc=<word>`**, one word of a fixed list, which the page turns
  into a sentence and removes. The code and the state are left in no address bar nor history, and nothing in
  the request can choose where the browser goes.
- **The client's secret is in the vault**, as `oidc_client_secret`, in one value with the issuer and the
  client it was given for; the rest is one row of a new table of `browser.db`. A crash between the two
  writes, or a backup made then, can leave them at two moments: the secret is used only for the client it
  names, and is otherwise as missing. Changing the address or the client asks for the secret again.
- **Only Administration › Connexion handles that secret**, because only it asks for the proof above. The
  general secrets neither list, replace nor delete it, and `{secret:oidc_client_secret}` is refused in the
  declaration of an MCP server, which could send it anywhere.
- **Without a readable secret this way is closed.** When the vault is locked or the secret gone, this way is closed, Administration and
  health say why (`oidc_problem`), and the assistant starts all the same.
- **Where it may be used follows the password's rule**: the address the browser uses must be the
  assistant's own, over HTTPS, loopback, private or Tailscale. The callback address is made from it.
- **The provider is asked only when the owner presses the button.** The first screen, the start, the link
  and the password never wait for it. A failure is remembered for 5 seconds, so that those who press next
  do not wait in turn. Its keys are read again at each sign-in, so a change of keys needs nothing. The routes have
  a request budget of their own.

## Considered options

- *`axum-oidc`*: built on older versions of the crates used here, with a session of its own.
- *A `Lax` session cookie*: the callback would then know the session, and so would every link another site
  makes to the assistant.
- *An intermediate page that asks again from the assistant's own site*: it would bring the `Strict` cookie, and keep the
  code in an address for longer. The browser is already known by the other cookie.
- *Linking whoever signs in first*: anyone with an account at the provider could be first.
- *A public client, without a secret*: PKCE would be enough for the exchange, but a provider then accepts anybody who
  knows the client's name. Every self-hosted provider can give a secret.
- *Turning the password off when an identity is linked*: they are two separate options.

## Consequences

`openidconnect` brings `rsa` 0.9, named by RUSTSEC-2023-0071: a private key can leak through the time its
operations take. This program holds no RSA private key; it only checks signatures with public ones. The
advisory has no fixed version, so a check of advisories added later must list it with this reason. The
crate also brings `oauth2`, `chrono` and elliptic curves, and no HTTP client or TLS of its own.

Whoever controls the provider can sign in as the owner. That is what linking means, and its accounts are to
be protected accordingly. Signing out at the provider does not disconnect the browsers here: their sessions
last 30 days and are ended in Administration › Appareils.

A backup holds the provider's address, the client identifier and the owner's `sub`, and the secret only
inside the encrypted vault. A restore keeps the linked identity. An older release opens the same
`browser.db` and ignores the new table; its secret then stays in the vault until this version is back.

The access log of a proxy holds the address of the callback, with its code and state. The code serves once,
and only with what the server remembers and the cookie of the browser that asked: who reads the log later can
do nothing with it.

Turned off while the vault is locked, this way closes and its settings and identity are erased, but the secret
stays in the vault, encrypted and unused, until another provider is set up.

While authentication is off ([ADR 0044](0044-no-authentication-option.md)), this way is neither offered, used
nor changed: all its routes answer `409 authentication_off`.

A home reached at two addresses (`127.0.0.1` and `localhost`) has two callback addresses, and the one the
page shows is that of the address it is open at.

Requests under way are in memory: a restart of the assistant between leaving for the provider and coming back
asks to start again.

Tried on 2026-12-22 with Authelia 4.39.28 behind Caddy 2.11.9 and Chromium.
