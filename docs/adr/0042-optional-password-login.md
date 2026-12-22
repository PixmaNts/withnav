# The owner can sign in with an e-mail and a password, off by default

Status: accepted (owner, 2026-12-22: a simple sign-in with an e-mail and a password, and it must stay
optional). OpenID Connect comes later as a second option beside it.

## Context

A browser enters with a single-use link ([ADR 0039](0039-paired-browser-adds-devices.md)). Each new
browser, and each one whose 30 days are over, needs another connected browser or a terminal on the
machine. A password removes that need, and gives anyone who reaches the page something to guess.

## Decision

- **Off until the owner turns it on** in Administration › Connexion. While it is off, the sign-in
  route answers `404` like any unknown path, and the page is the pairing screen. The link always
  works, with the password on or off.
- **One account, in a table of its own** in `browser.db`, whose row exists only while the password is
  on. How each session was opened is in another new table. The tables release 0.11.0 knows are
  unchanged, because it inserts into some without naming columns: it can open the file after a rollback.
- **Argon2id, 19 MiB, 2 passes, 1 lane** (OWASP's minimum), with a random salt. The figures are stored
  with the hash, so raising them leaves the current password valid. 12 characters at least, no rule on
  which ones, 1,024 bytes at most.
- **A wrong e-mail costs the same hash and gets the same answer** as a wrong password.
- **Failures slow down, they never lock.** After each failure the next try of the same client address
  waits longer, from half a second to four. One hash runs at a time, eight wait at most, the rest are
  refused at once: a crowd of requests cannot take the memory.
- **A forgotten password is replaced from the terminal.** Changing it, or turning it off, asks for the
  current one, except in a session opened by a link the command line printed: whoever runs commands on
  the machine already holds everything. A link made by another browser does not give that right.
- **Changing the password disconnects the other browsers** and cancels pending links. A sign-in being
  checked against the old password at that moment opens nothing.
- **Never in clear on a public network.** Setting or using the password is refused over plain HTTP,
  except at a loopback, private or Tailscale address. A domain name other than `localhost` does not
  count as private: nothing says where it leads.
- **The e-mail is never given back**, not even to the owner's page. The public route names the ways that
  are open and nothing else. Health says only whether the password is on.

## Considered options

- *Asking only for a confirmation to turn it off*: turning it off and on again would then have replaced
  the password without the current one.
- *Locking the account after some failures*: anyone who reaches the page could keep the owner out.
- *Refusing instead of delaying the first tries*: the owner who mistypes once would have to time the
  next try himself.

## Consequences

Someone sharing the owner's address, for example behind a proxy the service does not know, can make the
owner's own tries wait or be refused for some seconds. The link is not slowed down.

A session opened from the terminal can replace the password for as long as it lives, up to 30 days.

A backup contains the e-mail and the hash. A guessed hash opens the page, so a backup is to be protected
like the keys it already holds.

Another way to sign in adds its line to the public route, its field to the administration state and its
word for the sessions it opens. It shares the session, the list of devices and their disconnection.
