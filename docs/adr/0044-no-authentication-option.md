# The owner can turn authentication off, from the file or the command line only

Status: accepted (owner, 2026-12-22: authentication must be optional too, with none at all through a
configuration option, clearly documented as dangerous and with an explicit warning in the log at every
start).

## Context

A browser enters with a link ([ADR 0039](0039-paired-browser-adds-devices.md)) or a password
([ADR 0042](0042-optional-password-login.md)). Behind a proxy that already asks for a login, or on a
private network of one person, the owner may want neither. Whoever is let in reads the secrets' names,
runs tools and changes files, so the option gives the whole assistant to whoever reaches the address.

Without a session, another website is the second danger. A website can make its own name lead to a
private address (DNS rebinding). The browser then takes the assistant for a part of that website and
lets it read every answer; no `Origin` is sent with a read. The session cookie stopped this until now,
because a browser never sends it under another name.

## Decision

- **Two ways to turn it off**: `"authentication": "off-anyone-can-take-control"` in
  `config/assistant.json`, for every run, or `serve --dangerously-disable-authentication`, for one. The
  names say what they do. Any other value of the key refuses to start.
- **Never from the page.** No route reads or changes the key; a save of the other settings keeps it.
- **Every start warns** in a block of several lines on the terminal, which no log level silences, and in
  a line of the log: what is open, at which address, and how to undo it. The words are stronger when an
  address is neither this machine nor a private one. A domain name and a listener on every interface
  count as public, because nothing says who reaches them. `health` and `restore` print the block too.
- **It is not a fault.** `health` reports `authentication: "off"` and still succeeds.
- **The page always shows it**, on every screen, with nothing to close it.
- **The checks of a change stay**: the request header and the `Origin`.
- **Only the host's own names are served** while it is off: the listen address, `localhost` on a
  loopback listener, and the public address. Every route is concerned, the page, the streams, the
  downloads and unknown paths included. Another `Host`, none, or two, get `403 host`.
- **The bearer and the webhook keep their rules.** A bearer that is presented is still checked and still
  only reads.
- **What exists is frozen.** Sessions, links and the password are neither used nor changed: their routes
  answer `409 authentication_off`. All of it works again once authentication is back.

## Considered options

- *A boolean such as `"authentication": false`*: too easy to write without knowing what it opens.
- *Refusing a public address*: the sensible case is often a proxy with a public name, which cannot be
  told from a mistake.
- *Checking the `Host` name with authentication on too*: the session already stops this attack, and a
  home reached under a name nobody declared would stop working.

## Consequences

A host that listens on every interface answers only at that address and at the loopback one, where the
updater checks a new release. To reach it from elsewhere, listen on the address to use or declare
`--public-origin`.

A proxy must pass the public name on as `Host`, or the address it connects to.

Any program and any person on the machine or the network can use the assistant: the `Host` check stops
websites, not them.

A release without this option refuses to start on a file that holds the key. Remove it before going back.
