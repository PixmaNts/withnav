# Installer Bosco sur NixOS

Le flake contient un module, `services.bosco`. Bosco tourne alors comme un service du système, sous son propre utilisateur, et garde tout dans `/var/lib/bosco`.

Votre configuration NixOS règle l’adresse, le proxy et les secrets. La page règle le reste : modèles, personas, fuseau horaire, sauvegardes. Le module n’écrit jamais les réglages de la page.

## La plus petite configuration

Dans `flake.nix` :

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

Ne faites pas suivre votre `nixpkgs` à `withnav` : une version de NixOS peut avoir un Rust trop ancien pour le compiler.

Bosco écoute sur `http://127.0.0.1:8711`, pour cette machine seulement.

## Le premier lien

Sur le serveur :

```sh
sudo bosco pair
```

Ouvrez le lien dans votre navigateur dans les 5 minutes. Il sert une fois. Si vous avez réglé l’adresse publique dans la page plutôt que dans `publicUrl`, ajoutez `--url` et cette adresse.

`bosco` est le programme, lancé sur les fichiers du service : `sudo bosco health`, `sudo bosco backup /chemin`. Le chemin doit être absolu, dans un dossier où l’utilisateur `bosco` peut écrire. Sans `sudo`, il refuse et vous montre la commande à taper. N’utilisez pas `bosco install-service` ici.

## Le coffre

Sans clé, le [coffre des secrets](install.md#5-créer-le-coffre-des-secrets) reste verrouillé : la page ne peut garder aucun secret, et vous ne pouvez pas régler de fournisseur d’identité.

1. Créez la clé, une seule fois :

   ```sh
   sudo install -d -m 700 /var/lib/secrets
   sudo sh -c 'umask 077; head -c 32 /dev/urandom > /var/lib/secrets/bosco-vault.key'
   ```

2. Donnez son chemin :

   ```nix
   services.bosco.vaultKeyFile = "/var/lib/secrets/bosco-vault.key";
   ```

3. Après `nixos-rebuild switch`, vérifiez. Vous devez lire `state: unlocked` :

   ```sh
   sudo bosco vault status
   ```

**Gardez une copie de ce fichier ailleurs.** Aucune sauvegarde ne le contient, et personne ne peut lire vos secrets sans lui. Pour cette raison, le module refuse un fichier de secret placé dans `/var/lib/bosco`, que les sauvegardes copient.

sops-nix et agenix conviennent aussi : donnez le chemin du fichier qu’ils écrivent. Pour une clé binaire avec sops-nix, utilisez `format = "binary"`.

Écrivez toujours ces chemins entre guillemets. Sans guillemets, Nix copierait le fichier dans son magasin, que tout le monde peut lire sur la machine ; le module le refuse.

### Les autres secrets

Vous pouvez saisir les clés des modèles dans la page. Pour les donner plutôt depuis le système :

```nix
services.bosco.credentials = {
  OPENROUTER_API_KEY = "/run/secrets/openrouter";
  telegram-bot-token = "/run/secrets/bosco-telegram";
};
```

Chaque fichier contient une valeur. Le nom d’une clé de modèle est celui que sa connexion utilise. Bosco la lit à son démarrage, pour les connexions déjà enregistrées : enregistrez d’abord la connexion dans la page, puis lancez `sudo systemctl restart bosco`. `services.bosco.environmentFile` prend plutôt un seul fichier de lignes `NOM=valeur`.

## Avec Caddy et Authelia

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
          client_secret = "$pbkdf2-sha512$310000$…"; # l’empreinte, jamais le secret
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

Après un premier `nixos-rebuild switch`, l’utilisateur `authelia-main` existe, mais Authelia ne démarre pas encore : c’est normal. Donnez-lui ses secrets et votre compte :

1. Créez ses secrets :

   ```sh
   sudo install -d -m 700 /var/lib/authelia-secrets
   sudo sh -c 'umask 077; cd /var/lib/authelia-secrets
     for name in jwt storage session hmac; do openssl rand -hex 32 > $name; done
     openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out issuer.pem'
   sudo chown -R authelia-main: /var/lib/authelia-secrets
   ```

2. Choisissez votre mot de passe. La commande le demande et affiche son empreinte, après `Digest:` :

   ```sh
   authelia crypto hash generate argon2
   ```

3. Écrivez votre compte dans un fichier `users.yml`, avec cette empreinte :

   ```yaml
   users:
     alice:
       displayname: "Alice"
       email: "alice@example.com"
       password: "$argon2id$…"
   ```

4. Mettez ce fichier à sa place, puis démarrez Authelia :

   ```sh
   sudo install -o authelia-main -g authelia-main -m 600 users.yml /var/lib/authelia-main/users.yml
   sudo systemctl restart authelia-main
   ```

Si vous avez déjà Authelia, ajoutez seulement le client. La page [Accès](sign-in.md#se-connecter-avec-authelia-ou-un-autre-fournisseur) dit comment créer le secret et son empreinte.

Ensuite :

1. Lancez `sudo bosco pair` : le lien est à votre adresse publique. Ouvrez-le.
2. Dans « Administration », « Connexion », réglez Authelia avec le secret du client, puis liez votre identité.

Bosco doit joindre `https://auth.example.com` depuis le serveur. Si vos certificats viennent de votre propre autorité, ajoutez-la à `security.pki.certificateFiles`.

Il est inutile de mettre aussi Authelia devant Bosco (`forward_auth`) : Bosco vous demande déjà qui vous êtes.

## Ce que les personas peuvent faire

Un persona qui a le shell trouve Git, `ssh`, ripgrep et les outils habituels. Ajoutez les autres, aussi pour vos serveurs MCP :

```nix
services.bosco.extraPackages = [ pkgs.nodejs pkgs.uv pkgs.python3 ];
```

Il a le réseau et son propre dossier. Le reste du système est en lecture seule, et `/home` est caché. Pour ouvrir un autre dossier :

```nix
services.bosco.readWritePaths = [ "/srv/notes" ];
```

Le dossier doit exister, et l’utilisateur `bosco` doit avoir le droit d’y écrire.

Cela protège le reste du serveur. Cela ne protège pas Bosco de ses propres personas : un shell peut lire tout ce que Bosco lit, la clé du coffre comprise. Ne donnez le shell qu’à un persona à qui vous confieriez cela.

### Les agents extérieurs

Pour un [agent extérieur](outside-agents.md) sur ce serveur, le programme doit être dans le `PATH` du service : ajoutez-le, avec `node` s’il en a besoin, à `services.bosco.extraPackages`. Il tourne sous le compte `bosco`, dont le dossier personnel est `stateDir` : c’est ce compte qui doit être connecté au service de l’agent. Son dossier de travail doit être dans `stateDir` ou dans `services.bosco.readWritePaths` s’il doit y écrire.

### Lui ouvrir une autre machine

Bosco tourne sous son propre compte, `bosco`, qui n’a aucune clé SSH. Créez-lui la sienne, puis affichez-la :

```bash
sudo -u bosco mkdir -p -m 700 /var/lib/bosco/.ssh
sudo -u bosco ssh-keygen -t ed25519 -N '' -C bosco -f /var/lib/bosco/.ssh/id_ed25519
sudo cat /var/lib/bosco/.ssh/id_ed25519.pub
```

Ajoutez cette ligne au fichier `~/.ssh/authorized_keys` du compte choisi sur l’autre machine, de préférence un compte sans droits d’administration. Relevez l’empreinte de cette machine, sur la machine elle-même :

```bash
ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub
```

Puis connectez-vous une fois depuis le serveur de Bosco. N’acceptez que si l’empreinte affichée est la même :

```bash
sudo -u bosco ssh vous@machine true
```

Si vous avez changé `stateDir`, remplacez `/var/lib/bosco` par votre dossier. Cette clé n’a pas de mot de passe : qui la copie a le même accès que Bosco. Les sauvegardes faites par Bosco ne la contiennent pas ; après une restauration ailleurs, créez-en une nouvelle. Pour retirer l’accès, effacez la ligne de `authorized_keys`.

## Les sauvegardes

Chaque nuit, une sauvegarde va dans `/var/lib/bosco/backups`. Mettez-les sur un autre disque :

```nix
services.bosco.backupDir = "/mnt/backup/bosco";
```

Donnez-lui un dossier à lui seul : il devient privé, à l’utilisateur `bosco`.

Pour en restaurer une :

```sh
sudo systemctl stop bosco
sudo mv -T /var/lib/bosco /var/lib/bosco.before
sudo install -d -o bosco -g bosco -m 700 /var/lib/bosco
sudo bosco restore /mnt/backup/bosco/backup-…
sudo systemd-tmpfiles --create --prefix=/var/lib/bosco
sudo systemctl start bosco
```

Quelques secondes plus tard, demandez un nouveau lien avec `sudo bosco pair` : la restauration a déconnecté tous les appareils.

Sans `backupDir`, les sauvegardes sont maintenant dans `/var/lib/bosco.before/backups` : donnez ce chemin à `restore`. Une fois que tout va bien, remettez-les à leur place :

```sh
sudo install -d -o bosco -g bosco -m 700 /var/lib/bosco/backups
sudo sh -c 'mv -n /var/lib/bosco.before/backups/* /var/lib/bosco/backups/'
```

Ne supprimez `/var/lib/bosco.before` qu’après cela : sans `backupDir`, il contient vos seules copies.

## Mettre à jour

```sh
nix flake update withnav
sudo nixos-rebuild switch --flake .#server
```

La version installée est écrite en bas d’« Administration » (« Version installée »).

Avant le premier démarrage d’une nouvelle version, une sauvegarde est écrite. Si elle échoue, faute de place par exemple, Bosco démarre quand même et le journal le dit : `journalctl -u bosco`. Elle s’appelle `backup-…-before-…`, et c’est vous qui la supprimez dans la page.

**La 0.16.1 refuse les données et les sauvegardes de la 0.16.0, et les laisse telles quelles.** Elle ne démarre pas, et le journal dit `comes from another version of Bosco`. [Revenez en arrière](#revenir-en-arrière), ou partez d’un dossier vide, où tout ce que règle la page est à refaire :

```sh
sudo systemctl stop bosco
sudo mv -T /var/lib/bosco /var/lib/bosco.before
sudo systemd-tmpfiles --create --prefix=/var/lib/bosco
sudo systemctl start bosco
```

Demandez ensuite [le premier lien](#le-premier-lien).

### Revenir en arrière

`nixos-rebuild switch --rollback` ramène l’ancien programme. Si la nouvelle version avait refusé les données, elle n’y a rien changé : l’ancienne les retrouve telles quelles. Si vous étiez parti d’un dossier vide, arrêtez d’abord Bosco et remettez `/var/lib/bosco.before` à sa place.

## Sans authentification (dangereux)

`services.bosco.dangerouslyDisableAuthentication = true` laisse entrer sans rien demander. **Quiconque atteint l’adresse contrôle alors Bosco entièrement**, et tout programme du serveur aussi. `nixos-rebuild` vous avertit à chaque fois. Lisez d’abord [le seul cas raisonnable](sign-in.md#désactiver-lauthentification-dangereux).

## Toutes les options

| Option | Par défaut | Rôle |
|---|---|---|
| `enable` | `false` | active le service |
| `listenAddress`, `port` | `127.0.0.1`, `8711` | où Bosco écoute ; n’ouvre pas le pare-feu |
| `publicUrl` | `null` | l’adresse de votre navigateur, derrière un proxy |
| `trustedProxies` | `[ ]` | les adresses d’où les proxys se connectent |
| `stateDir` | `/var/lib/bosco` | tout ce que Bosco garde |
| `backupDir` | `null` | un autre dossier pour les sauvegardes |
| `backupBeforeUpgrade` | `true` | une sauvegarde avant une nouvelle version |
| `vaultKeyFile` | `null` | la clé du coffre |
| `credentials` | `{ }` | un fichier par secret |
| `environmentFile` | `null` | un fichier de variables |
| `extraPackages` | `[ ]` | des programmes pour les personas et les serveurs MCP |
| `readWritePaths` | `[ ]` | d’autres dossiers ouverts aux personas |
| `extraArgs` | `[ ]` | d’autres arguments pour `serve` |
| `dangerouslyDisableAuthentication` | `false` | aucune connexion demandée |
| `package` | celui du flake | le programme |

Suite : [connecter un modèle](first-start.md).
