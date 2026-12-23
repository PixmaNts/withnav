# The personal assistant is named Bosco, technical names included

Status: accepted (owner, 2026-12-22: the product is named Bosco, and its names change before it is
installed on a server).

## Context

The program had a working name, `assistant`, and `withnav-assistant` for its service. A program, a service
or a folder gets harder to rename with each installation, and the owner was still the only user.

## Decision

- **What a person or a model reads says Bosco.** The Coordinator stays the persona one talks to.
- **These names change, in 0.12**: the programs `bosco` and `bosco-n1-worker`, the archives
  `bosco-<version>-<target>.tar.gz`, `bosco.service`, the variables `BOSCO_*`, `config/bosco.json`, the
  default folders, `product` in health and the user agents.
- **Without `--home` the configuration is `~/.config/bosco/config`.** `~/.config/bosco` holds the vault's
  key, which must stay out of the configuration, because backups copy that folder whole.
- **These stay, because data refers to them or because they name no product**: the persona id `coordinator`
  and the agent id `assistant`; the memory scope `assistant-persona:<id>`; the databases, `secrets.vault`
  and the text inside its check value; `assistant_version` in a backup's manifest; the `"withnav"` key of
  `persona-mcp.json`; the cookies, the header `X-Assistant-Request` and the page's storage keys; the crates,
  the repository and the signing key.
- **Nothing is read under an old name.** Only the list of folders personas are kept out of still holds them.

## Consequences

An installation of 0.11 is not carried over: it looks for `assistant-<version>-…` archives and sees no
update. From 0.12 on, updates install themselves as before.
