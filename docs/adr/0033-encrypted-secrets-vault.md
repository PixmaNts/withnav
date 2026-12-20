# Named secrets are sealed in an encrypted vault whose key is delivered outside the home

Date: 2026-12-20

Status: Accepted. Related: [0031](0031-named-secrets.md),
[0027](0027-administration-providers-models.md). Implemented on `feat/secrets-vault` and
`feat/service-credentials`.

## Context

[ADR 0031](0031-named-secrets.md) put the owner's named secrets in `config/secrets.json`, plain
text protected only by its Unix mode. A copy of the home, a backup of it or any process running
as its user could read every value; §6 of
[the rights, guard and secrets specification](../architecture/assistant-tech/06-rights-guard-secrets.md)
decided instead that secrets at rest are encrypted, that the host tells a missing key from a
wrong one, and that a locked vault pauses only what needs a secret. The key is delivered by the
service's own channel (a systemd encrypted credential on the deployment, a private key file
outside the backed-up home as the fallback), never stored beside the vault.

## Decision

- **One authenticated-encrypted vault.** `config/secrets.vault` (mode 0600, written atomically)
  holds every named secret with a fresh random 96-bit nonce per encryption and
  ChaCha20-Poly1305 (`ring`). The associated data binds the ciphertext to its name and key:
  a 32-bit big-endian length prefix followed by the UTF-8 name, then the 16-byte key id (the
  first 16 bytes of SHA-256 of the key). Moving an entry to another name, or altering its
  ciphertext, fails authentication. Nonces and ciphertexts are hex-encoded in a small JSON
  document carrying a version, the key id, a sealed key-check value and each entry with its
  set time. No API answer, log line, error or health report carries a value or key material.
- **Key-check value.** A fixed known plaintext is sealed with the key under its own
  length-prefixed domain and the key id. At unlock its decryption and constant-time comparison
  with the known plaintext tell a wrong key (`locked:key_wrong`) from an absent one
  (`locked:key_missing`).
- **Key delivery.** The key is 32 raw random bytes. It is read from
  `$CREDENTIALS_DIRECTORY/vault-key` when that systemd credential exists, otherwise from the
  file named by `ASSISTANT_VAULT_KEY_FILE`, otherwise from
  `~/.config/withnav-assistant/vault.key`. A key file must be a regular file owned by the
  service's user in an owner-only mode (0400 or 0600; systemd delivers credentials as 0400) and
  outside the assistant home that backups copy; any other permissions, owner, length or location
  is refused, naming the path and never the bytes.
- **Service credentials.** The host bearer token, the Telegram bot token and the provider keys
  are delivered to the service as systemd encrypted credentials (`LoadCredentialEncrypted=`) in
  `$CREDENTIALS_DIRECTORY`, named `host-token`, `telegram-bot-token` and each provider's
  `api_key_env`; the vault key is the `vault-key` credential above. A credential file must be a
  regular file (never a symlink), owned by the service's user, owner-only (0400 or 0600), and
  reads with one trailing newline trimmed; any other shape, permission or owner is refused,
  naming the path and never the value, and no value is logged. A credential wins over the
  environment variable of the same name, which stays as a fallback: `serve` reads `host-token`
  before `ASSISTANT_TOKEN` (still validated), `telegram-bot-token` before
  `ASSISTANT_TELEGRAM_BOT_TOKEN` (the vault secret `telegram_bot_token` stays the last fallback,
  so Telegram still reaches the owner while the vault is locked). For `serve` only, and before
  the Tokio runtime or any other thread exists, each provider key credential is placed in the
  process environment under its `api_key_env` name, overriding an existing value; no other
  command loads them.
- **install-service.** `assistant install-service` creates the private credentials folder
  `$XDG_CONFIG_HOME/withnav-assistant/credentials` (0700) and adds one
  `LoadCredentialEncrypted=<name>:<absolute path>` line to the unit for each known `<name>.cred`
  file already present there (vault key, host token, each provider key, Telegram bot token),
  escaped like the rest of the unit. The env file stays a commented template. For every
  credential without a `.cred` file the next steps print the exact `systemd-creds encrypt --user`
  sealing command (the vault key is sealed from its plaintext key file, which the owner deletes
  only after `assistant vault status` under the service reports it unlocked). When the env file
  holds an uncommented secret line, `install-service` warns naming the variable and never the
  value. Sealing itself is an owner command, not a subcommand of the assistant.
- **States and failure mode.** The vault is `unlocked`, `locked:key_missing` or
  `locked:key_wrong`. A missing or wrong key does not stop `serve`: reads and writes of values
  refuse with an error saying the vault is locked, while names and set times remain listable
  (they are not secret). Administration › Secrets shows the state in French and disables
  edits; `PUT`/`DELETE /api/v1/admin/secrets/{name}` answer `409 vault_locked`;
  `/api/v1/health/detail` and `assistant health` report the state. A consumer that names a
  secret (an MCP `{secret:NAME}` declaration, the Telegram bot-token fallback) refuses what
  names it, naming the secret and the locked vault; a declaration with no secret reference is
  unaffected, so the host still starts and serves the screen.
- **Migration.** At host start or `assistant vault init`, when `config/secrets.json` exists and
  a valid key is available, every entry is encrypted into the vault, written atomically, the
  vault is read back and every value decrypted and compared, and only then is `secrets.json`
  deleted. Any failure keeps `secrets.json` and is reported. After migration no code path reads
  a value from the plaintext file; without a key the host starts locked and says
  `secrets.json present; run assistant vault init`.
- **Commands.** `assistant vault init` creates the key (never overwriting; parent directory
  0700, file 0600) and an empty or migrated vault, and refuses to create a new key for an
  existing vault. `assistant vault status` prints the state and where the key is looked for.
- **Backups and restore.** A backup copies the vault ciphertext with the configuration and
  never the key file (the key file is skipped even if misplaced in the home). Restore restores
  the ciphertext with mode 0600 and its next steps tell the owner to provide the same key file
  or systemd credential; a restored vault on another machine with a different key reports
  `locked:key_wrong`.
- **What stays plaintext until the owner seals it.** `install-service` never seals a value
  itself: an env file an owner filled in, and the plaintext `~/.config/withnav-assistant/vault.key`
  created by `vault init`, remain as they are (0600) until the owner runs the printed
  `systemd-creds encrypt --user` commands, installs the unit and deletes the vault key file after
  checking the service. `config/auth.json` keys stored from the Administration screen stay
  plaintext 0600 until provider keys move into the vault; a sealed provider credential overrides
  its environment variable but not a key stored in `auth.json`.
- **Out of this decision for now.** Provider keys moving from `config/auth.json` into the vault
  (shared with WithNav's `withnav-provider`, a later slice), launcher files (`omniroute.key`,
  `telegram.key`), rotation of the vault key with both keys at start, and the one-time secret
  entry link remain on their current plans.

## Consequences

- A stolen home or backup reveals secret names, set times and authenticated ciphertext, not
  values or the key; guessing the 32-byte key is infeasible. A stolen key file or credential
  still reveals the values, so its own permissions and the host's credential protection matter.
- Losing the key makes the vault unreadable (`locked:key_missing` or, with another key,
  `locked:key_wrong`); restoring a backup needs the same key file or credential, which the
  backup intentionally does not carry.
- The host remains diagnosable while locked: it starts, health reports the state, and the
  screen disables edits; the owner can run `assistant vault init` on an uninitialised home,
  supply the right key, or read why from the error naming the key path.
- Named secrets move out of `secrets.json`; until the provider keys and launcher files follow,
  `auth.json` remains plain-text 0600 and its compromise is still a full provider-key compromise.
- The Telegram bot token stays outside the vault so a locked vault does not silence Telegram;
  sealing it, the host token and the provider keys as systemd encrypted credentials means the
  home and its backups hold no copy of them, while an unsealed env file or vault key file still
  does until the owner completes the printed commands.
