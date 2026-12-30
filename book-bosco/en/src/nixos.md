# Install Bosco on NixOS

The flake holds a module, `services.bosco`. Bosco then runs as a system service, under its own user, and keeps everything in `/var/lib/bosco`.

Your NixOS configuration sets the address, the proxy and the secrets. The page sets the rest: models, personas, time zone, backups. The module never writes the page’s settings.

## The smallest configuration

In `flake.nix`:

```nix
{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";
  inputs.withnav.url = "github:PixmaNts/withnav";

  outputs = { nixpkgs, withnav, ... }: {
    nixosConfigurations.server = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        ./configuration.nix
        withnav.nixosModules.bosco
        { services.bosco.enable = true; }
      ];
    };
  };
}
```

Do not make `withnav` follow your `nixpkgs`: a NixOS release can have a Rust that is too old to build it.

Bosco listens on `http://127.0.0.1:8711`, for this machine only.

## The first link

On the server:

```sh
sudo bosco pair
```

Open the link in your browser within 5 minutes. It works once. If you set the public address in the page rather than in `publicUrl`, add `--url` and that address.

`bosco` is the program, run on the service’s files: `sudo bosco health`, `sudo bosco backup /path`. The path must be absolute, in a folder where the user `bosco` can write. Without `sudo`, it refuses and shows you the command to type. Do not use `bosco install-service` here.

## The vault

Without a key, the [secrets vault](install.md#6-create-the-secrets-vault) stays locked: the page can keep no secret, and you cannot set up an identity provider.

1. Make the key, once:

   ```sh
   sudo install -d -m 700 /var/lib/secrets
   sudo sh -c 'umask 077; head -c 32 /dev/urandom > /var/lib/secrets/bosco-vault.key'
   ```

2. Give its path:

   ```nix
   services.bosco.vaultKeyFile = "/var/lib/secrets/bosco-vault.key";
   ```

3. After `nixos-rebuild switch`, check. You must read `state: unlocked`:

   ```sh
   sudo bosco vault status
   ```

**Keep a copy of this file somewhere else.** No backup holds it, and nobody can read your secrets without it. For that reason, the module refuses a secret’s file inside `/var/lib/bosco`, which backups copy.

sops-nix and agenix work too: give the path of the file they write. For a binary key with sops-nix, use `format = "binary"`.

Always write these paths between quotes. Without quotes, Nix would copy the file to its store, which everyone on the machine can read; the module refuses it.

### Other secrets

You can type model keys in the page. To give them from the system instead:

```nix
services.bosco.credentials = {
  OPENROUTER_API_KEY = "/run/secrets/openrouter";
  telegram-bot-token = "/run/secrets/bosco-telegram";
};
```

Each file holds one value. The name of a model key is the one its connection uses. Bosco reads it when it starts, for the connections already saved: save the connection in the page first, then run `sudo systemctl restart bosco`. `services.bosco.environmentFile` takes one file of `NAME=value` lines instead.

## With Caddy and Authelia

```nix
{ pkgs, ... }:
{
  services.bosco = {
    enable = true;
    publicUrl = "https://bosco.example.com";
    trustedProxies = [ "127.0.0.1" ];
    vaultKeyFile = "/var/lib/secrets/bosco-vault.key";
  };

  services.caddy = {
    enable = true;
    virtualHosts."bosco.example.com".extraConfig = ''
      reverse_proxy 127.0.0.1:8711
    '';
    virtualHosts."auth.example.com".extraConfig = ''
      reverse_proxy 127.0.0.1:9091
    '';
  };
  networking.firewall.allowedTCPPorts = [ 80 443 ];

  environment.systemPackages = [ pkgs.authelia pkgs.openssl ];

  services.authelia.instances.main = {
    enable = true;
    secrets = {
      jwtSecretFile = "/var/lib/authelia-secrets/jwt";
      storageEncryptionKeyFile = "/var/lib/authelia-secrets/storage";
      sessionSecretFile = "/var/lib/authelia-secrets/session";
      oidcHmacSecretFile = "/var/lib/authelia-secrets/hmac";
      oidcIssuerPrivateKeyFile = "/var/lib/authelia-secrets/issuer.pem";
    };
    settings = {
      server.address = "tcp://127.0.0.1:9091/";
      authentication_backend.file.path = "/var/lib/authelia-main/users.yml";
      access_control.default_policy = "one_factor";
      session.cookies = [
        {
          domain = "example.com";
          authelia_url = "https://auth.example.com";
        }
      ];
      storage.local.path = "/var/lib/authelia-main/db.sqlite3";
      notifier.filesystem.filename = "/var/lib/authelia-main/notifications.txt";
      identity_providers.oidc.clients = [
        {
          client_id = "bosco";
          client_name = "Bosco";
          client_secret = "$pbkdf2-sha512$310000$…"; # the digest, never the secret
          authorization_policy = "one_factor";
          require_pkce = true;
          pkce_challenge_method = "S256";
          redirect_uris = [ "https://bosco.example.com/api/v1/sign-in/oidc/callback" ];
          scopes = [ "openid" ];
          token_endpoint_auth_method = "client_secret_basic";
        }
      ];
    };
  };
}
```

After a first `nixos-rebuild switch`, the user `authelia-main` exists, but Authelia does not start yet: this is normal. Give it its secrets and your account:

1. Make its secrets:

   ```sh
   sudo install -d -m 700 /var/lib/authelia-secrets
   sudo sh -c 'umask 077; cd /var/lib/authelia-secrets
     for name in jwt storage session hmac; do openssl rand -hex 32 > $name; done
     openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out issuer.pem'
   sudo chown -R authelia-main: /var/lib/authelia-secrets
   ```

2. Choose your password. The command asks for it and prints its digest, after `Digest:`:

   ```sh
   authelia crypto hash generate argon2
   ```

3. Write your account in a file `users.yml`, with this digest:

   ```yaml
   users:
     alice:
       displayname: "Alice"
       email: "alice@example.com"
       password: "$argon2id$…"
   ```

4. Put this file in its place, then start Authelia:

   ```sh
   sudo install -o authelia-main -g authelia-main -m 600 users.yml /var/lib/authelia-main/users.yml
   sudo systemctl restart authelia-main
   ```

If you already have Authelia, add only the client. The page [Sign in](sign-in.md#sign-in-with-authelia-or-another-provider) says how to make the secret and its digest.

Then:

1. Run `sudo bosco pair`: the link is at your public address. Open it.
2. In « Administration », **« Connexion »** (sign-in), set up Authelia with the client’s secret and link your identity.

Bosco must reach `https://auth.example.com` from the server. If your certificates come from an authority of your own, add it to `security.pki.certificateFiles`.

You do not need Authelia in front of Bosco as well (`forward_auth`): Bosco already asks who you are.

## What personas can do

A persona with the shell finds Git, `ssh`, ripgrep and the usual tools. Add the others, also for your MCP servers:

```nix
services.bosco.extraPackages = [ pkgs.nodejs pkgs.uv pkgs.python3 ];
```

It has the network and its own folder. The rest of the system is read-only, and `/home` is hidden. To open another folder:

```nix
services.bosco.readWritePaths = [ "/srv/notes" ];
```

The folder must exist, and the user `bosco` must have the right to write there.

This protects the rest of the server. It does not protect Bosco from its own personas: a shell can read all that Bosco reads, the vault’s key included. Give the shell only to a persona you would trust with it.

### Outside agents

For an [outside agent](outside-agents.md) on this server, the program must be in the service’s `PATH`: add it, with `node` if it needs it, to `services.bosco.extraPackages`. It runs as the `bosco` account, whose home folder is `stateDir`: that account must be signed in to the agent’s service. Its working folder must be in `stateDir` or in `services.bosco.readWritePaths` if it must write there.

### Open another machine to it

Bosco runs under its own account, `bosco`, which has no SSH key. Create one for it, then show it:

```bash
sudo -u bosco mkdir -p -m 700 /var/lib/bosco/.ssh
sudo -u bosco ssh-keygen -t ed25519 -N '' -C bosco -f /var/lib/bosco/.ssh/id_ed25519
sudo cat /var/lib/bosco/.ssh/id_ed25519.pub
```

Add that line to the `~/.ssh/authorized_keys` file of the account you choose on the other machine, preferably one without administration rights. Read the fingerprint of that machine, on the machine itself:

```bash
ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub
```

Then connect once from Bosco’s server. Accept only if the fingerprint shown is the same:

```bash
sudo -u bosco ssh you@machine true
```

If you changed `stateDir`, replace `/var/lib/bosco` with your folder. This key has no password: whoever copies it has the same access as Bosco. The backups Bosco makes do not contain it; after a restore elsewhere, create a new one. To take the access back, delete the line from `authorized_keys`.

## Backups

Every night a backup goes to `/var/lib/bosco/backups`. Put them on another disk:

```nix
services.bosco.backupDir = "/mnt/backup/bosco";
```

Give it a folder of its own: it becomes private to the user `bosco`.

To restore one:

```sh
sudo systemctl stop bosco
sudo mv -T /var/lib/bosco /var/lib/bosco.before
sudo install -d -o bosco -g bosco -m 700 /var/lib/bosco
sudo bosco restore /mnt/backup/bosco/backup-…
sudo systemd-tmpfiles --create --prefix=/var/lib/bosco
sudo systemctl start bosco
```

A few seconds later, ask for a new link with `sudo bosco pair`: the restore disconnected all devices.

Without `backupDir`, the backups are now in `/var/lib/bosco.before/backups`: give that path to `restore`. Once all is well, put them back:

```sh
sudo install -d -o bosco -g bosco -m 700 /var/lib/bosco/backups
sudo sh -c 'mv -n /var/lib/bosco.before/backups/* /var/lib/bosco/backups/'
```

Remove `/var/lib/bosco.before` only after that: without `backupDir`, it holds your only copies.

## Update

```sh
nix flake update withnav
sudo nixos-rebuild switch --flake .#server
```

The installed version is written at the foot of « Administration » (**« Version installée »**).

Before a new version starts for the first time, a backup is written. If it fails, for want of space for example, Bosco starts all the same and the journal says so: `journalctl -u bosco`. It is named `backup-…-before-…`, and you delete it yourself in the page.

**0.16.1 refuses the data and the backups of 0.16.0, and leaves them as they are.** It does not start, and the journal says `comes from another version of Bosco`. [Go back](#go-back), or start from an empty folder, where everything the page sets has to be set up again:

```sh
sudo systemctl stop bosco
sudo mv -T /var/lib/bosco /var/lib/bosco.before
sudo systemd-tmpfiles --create --prefix=/var/lib/bosco
sudo systemctl start bosco
```

Then ask for [the first link](#the-first-link).

### Go back

`nixos-rebuild switch --rollback` brings the old program back. If the new version had refused the data, it changed nothing in it: the old one finds it as it was. If you had started from an empty folder, first stop Bosco and put `/var/lib/bosco.before` back in its place.

## Without authentication (dangerous)

`services.bosco.dangerouslyDisableAuthentication = true` lets anyone in without asking. **Whoever reaches the address then controls Bosco entirely**, and any program on the server does too. `nixos-rebuild` warns you each time. Read [the only sensible case](sign-in.md#turn-authentication-off-dangerous) first.

## All the options

| Option | Default | Role |
|---|---|---|
| `enable` | `false` | turns the service on |
| `listenAddress`, `port` | `127.0.0.1`, `8711` | where Bosco listens; opens no firewall |
| `publicUrl` | `null` | the address of your browser, behind a proxy |
| `trustedProxies` | `[ ]` | the addresses the proxies connect from |
| `stateDir` | `/var/lib/bosco` | everything Bosco keeps |
| `backupDir` | `null` | another folder for the backups |
| `backupBeforeUpgrade` | `true` | a backup before a new version |
| `vaultKeyFile` | `null` | the vault’s key |
| `credentials` | `{ }` | one file for each secret |
| `environmentFile` | `null` | one file of variables |
| `extraPackages` | `[ ]` | programs for personas and MCP servers |
| `readWritePaths` | `[ ]` | other folders open to personas |
| `extraArgs` | `[ ]` | more arguments for `serve` |
| `dangerouslyDisableAuthentication` | `false` | no sign-in at all |
| `package` | the flake’s | the program |

Next: [open the page and connect a model](first-start.md).
