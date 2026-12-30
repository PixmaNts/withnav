# The personal assistant is named Bosco, technical names included

Status: accepted (owner, 2026-12-22: the product is named Bosco, and its names change before it is
installed on a server).

## Context

The program had a working name, `assistant`, and `withnav-assistant` for its service. A program, a service
or a folder gets harder to rename with each installation, and the owner was still the only user.

## Decision

- **What a person or a model reads says Bosco.** The persona one talks to is Bosco too *(added 2026-12-27; it
  was the Coordinator until then, and the older records still call it so)*.
- **These names change, in 0.12**: the programs `bosco` and `bosco-n1-worker`, the archives
  `bosco-<version>-<target>.tar.gz`, `bosco.service`, the variables `BOSCO_*`, `config/bosco.json`, the
  default folders, `product` in health and the user agents.
- **Without `--home` the configuration is `~/.config/bosco/config`.** `~/.config/bosco` holds the vault's
  key, which must stay out of the configuration, because backups copy that folder whole.
- **These stay, because data refers to them or because they name no product**: `engine.db`, `browser.db`,
  `withnav.db`, `secrets.vault` and the text inside its check value; the `"withnav"` key of
  `persona-mcp.json`; the repository and the signing key.
- **The other names in the code followed on 2026-12-27**: the persona and agent id `bosco`, `data/bosco.db`,
  `bosco_version` in a backup's manifest, the cookies, the header `X-Bosco-Request`, the page's storage keys
  and the crates.
- **Nothing is read under an old name.**

## Consequences

An installation of 0.11 is not carried over: it looks for `assistant-<version>-…` archives and sees no
update.
