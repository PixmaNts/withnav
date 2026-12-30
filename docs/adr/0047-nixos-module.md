# On NixOS, Bosco is a system service whose configuration belongs to the page

Status: accepted (owner, 2026-12-22: a package and a service for NixOS, able to receive the public
address, the trusted proxies and the secrets).

## Context

`install-service` writes a user unit and a credentials folder in a home. On NixOS the system's configuration decides which program runs,
and what is written in it ends in a store everyone on the machine can read.

## Decision

- **`services.bosco` is a system service with a user of its own**, `bosco`, and one folder,
  `/var/lib/bosco`, given to the program as `--home`. It does not use `install-service`.
- **The module sets only what `serve` takes on its command line**: the address, the public address, the
  trusted proxies, and the dangerous option of [ADR 0044](0044-no-authentication-option.md), which also
  warns at evaluation. It writes no file of `config/`: the page does, and two writers would undo each
  other. The time zone is one of the page's settings; the language is the system's.
- **The system updates the program.** Bosco never replaces itself; a new version comes with the module.
- **Secrets are paths, never values.** Their type refuses a path of the store and a path literal, which Nix
  would copy there.
- **A credential of a system service is accepted as systemd makes it.** With systemd 260, a service that runs
  as another user than root gets a file owned by root, in mode 0440, with an access rule that lets that user
  read. `credentials.rs` accepts a regular file, never a symlink, that is owner-only, or root's in mode 0440,
  and refuses the rest.
- **The vault's key is copied to `/run/bosco`**, in memory, when the service starts: the vault takes only an
  owner-only key, which a credential of a system service is not, and `bosco vault status` run by the wrapper
  is outside the service, where credentials do not exist.
- **The vault's key file is judged by its mode** (accepted by the owner, 2026-12-30): a regular file, never a
  symlink, of 32 bytes, that its owner alone reads, outside what backups copy (paths compared resolved).
  Nobody checks whose file it is, which user the service runs as, or the access rules systemd sets. So a
  file of root in mode 0440 given as another credential is accepted even where a whole group may read it.
  That exception is for the other credentials only: the key passes on its mode alone, readable with no
  group or other bit, which a root:0440 file is not.
  The first version read the access rule; on a machine of one owner the case it guarded against does not
  happen.
- **`bosco` in the system's path is a wrapper.** Run by root, it becomes the user `bosco`, with none of the
  caller's environment, on the service's folder; `pair` gives the link at the public address. Run by anyone
  else, it refuses and shows the command with `sudo`.
- **The hardening leaves personas what they are allowed to do.** They have the network, a shell, programs,
  just-in-time compilers and the sandbox of a headless browser. The system is read-only, `/home` is hidden,
  and there is no way to more privileges. Folders outside the service's own are opened one by one with
  `readWritePaths`.
- **A backup is written before another version starts for the first time**, by the new program, before it
  changes the databases. If it fails, the service starts all the same: a database of another version is
  refused and left as it is, never converted.

## Considered options

- *`DynamicUser`*: the wrapper, the backups on another disk and the rights on shared folders need a user that
  has a name and a number that stay.
- *A user service with linger*: the unit of `install-service` as it is, but its secrets, its folders and its
  updates would be outside the system's configuration.
- *`MemoryDenyWriteExecute`, `RestrictNamespaces`, `PrivateUsers`*: they break Node.js or the sandbox of
  Chromium, which MCP servers and personas run.
- *Reading the access rule systemd writes*, as the first version did: it refuses a file of root that a
  group reads, at the price of code about the kernel's rules for a file the owner places himself.
- *Options for models, personas or the time zone*: the page changes them all the time.

## Consequences

- Whoever may use a persona's shell reads what the service reads: its files, its credentials and the vault's
  key. The hardening protects the rest of the machine from it, not Bosco from itself.
- The backup follows the version number. Two builds of one version, as on a development branch, give none.
- Going back to an older system does not bring the data back. An older program refuses a newer `engine.db`
  without touching it, and the service keeps trying; the way back is to restore the backup.
- systemd 260 starts nothing when the path of a credential has a space; the module refuses such a path.
- systemd, systemd-tmpfiles and the shell quote a path differently, and one of them could give another folder
  to the service. The module refuses the few characters they read differently instead of escaping them.
- A secret's file inside the state or backup folder is refused: backups would hold it beside what it opens.

Tried on 2026-12-22 in virtual machines with NixOS unstable (`nix flake check` runs them), with Caddy,
Authelia and Chromium.
