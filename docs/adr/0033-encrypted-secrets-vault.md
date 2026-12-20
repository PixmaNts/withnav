# Named secrets are sealed in an encrypted vault whose key is delivered outside the home

Date: 2026-12-20

Status: Accepted. Related: [0031](0031-named-secrets.md),
[0027](0027-administration-providers-models.md). Implemented on `feat/secrets-vault`.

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
  `~/.config/withnav-assistant/vault.key`. A key file must be a regular file of mode 0600 owned
  by the service's user and outside the assistant home that backups copy; any other
  permissions, owner, length or location is refused, naming the path and never the bytes.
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
- **Out of this decision for now.** Provider keys in `config/auth.json` (shared with
  WithNav's `withnav-provider`, a later slice), launcher files (`omniroute.key`, `telegram.key`,
  `host-token`), the Telegram bot token's move into the systemd credential
  (`install-service` credential wiring), rotation with both keys at start, and the one-time
  secret entry link remain on their current plans.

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
