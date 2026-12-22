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
    nixosConfigurations.serveur = nixpkgs.lib.nixosSystem {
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

Ouvrez le lien dans votre navigateur dans les 5 minutes. Il sert une fois.

`bosco` est le programme, lancé sur les fichiers du service : `sudo bosco health`, `sudo bosco backup /chemin`. Sans `sudo`, il refuse et vous montre la commande à taper. N’utilisez pas `bosco install-service` ici.

## Le coffre

Sans clé, le [coffre des secrets](first-start.md) reste verrouillé : la page ne peut garder aucun secret, et vous ne pouvez pas régler de fournisseur d’identité.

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

**Gardez une copie de ce fichier ailleurs.** Aucune sauvegarde ne le contient, et personne ne peut lire vos secrets sans lui.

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

Chaque fichier contient une valeur. Le nom d’une clé de modèle est celui que sa connexion utilise. `services.bosco.environmentFile` prend plutôt un seul fichier de lignes `NOM=valeur`.

## Avec Caddy et Authelia

```nix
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

Les secrets d’Authelia doivent appartenir à son utilisateur, `authelia-main`, qui existe après un premier `nixos-rebuild switch`. Créez-les à ce moment, puis redémarrez `authelia-main` :

```sh
sudo install -d -m 700 /var/lib/authelia-secrets
sudo sh -c 'umask 077; cd /var/lib/authelia-secrets
  for name in jwt storage session hmac; do openssl rand -hex 32 > $name; done
  openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out issuer.pem'
sudo chown -R authelia-main: /var/lib/authelia-secrets
```

Si vous avez déjà Authelia, ajoutez seulement le client. La page [Se connecter](sign-in.md#se-connecter-avec-authelia-ou-un-autre-fournisseur) dit comment créer le secret et son empreinte.

Ensuite :

1. Lancez `sudo bosco pair` : le lien est à votre adresse publique. Ouvrez-le.
2. Dans « Administration », « Connexion », réglez Authelia avec le secret du client, puis liez votre identité.

Bosco doit joindre `https://auth.example.com` depuis le serveur. Si vos certificats viennent de votre propre autorité, ajoutez-la à `security.pki.certificateFiles`.

Il est inutile de mettre aussi Authelia devant Bosco (`forward_auth`) : Bosco vous demande déjà qui vous êtes.

## Ce que les personas peuvent faire

Une persona qui a le shell trouve Git, ripgrep et les outils habituels. Ajoutez les autres, aussi pour vos serveurs MCP :

```nix
services.bosco.extraPackages = [ pkgs.nodejs pkgs.uv pkgs.python3 ];
```

Elle a le réseau et son propre dossier. Le reste du système est en lecture seule, et `/home` est caché. Pour ouvrir un autre dossier :

```nix
services.bosco.readWritePaths = [ "/srv/notes" ];
```

Le dossier doit exister, et l’utilisateur `bosco` doit avoir le droit d’y écrire.

Cela protège le reste du serveur. Cela ne protège pas Bosco de ses propres personas : un shell peut lire tout ce que Bosco lit, la clé du coffre comprise. Ne donnez le shell qu’à une persona à qui vous confieriez cela.

## Les sauvegardes

Chaque nuit, une sauvegarde va dans `/var/lib/bosco/backups`. Mettez-les sur un autre disque :

```nix
services.bosco.backupDir = "/mnt/backup/bosco";
```

Pour en restaurer une :

```sh
sudo systemctl stop bosco
sudo mv /var/lib/bosco /var/lib/bosco.before
sudo install -d -o bosco -g bosco -m 700 /var/lib/bosco
sudo bosco restore /mnt/backup/bosco/backup-…
sudo systemd-tmpfiles --create --prefix=/var/lib/bosco
sudo systemctl start bosco
sudo bosco pair
```

Sans `backupDir`, les sauvegardes sont maintenant dans `/var/lib/bosco.before/backups` : donnez ce chemin à `restore`. Supprimez `/var/lib/bosco.before` une fois que tout est vérifié.

## Mettre à jour

```sh
nix flake update withnav
sudo nixos-rebuild switch --flake .#serveur
```

La page ne propose pas de mise à jour ici : elle dit « Version de développement », c’est normal.

Avant le premier démarrage d’une nouvelle version, une sauvegarde est écrite. Elle s’appelle `backup-…-before-…`, et c’est vous qui la supprimez dans la page.

### Revenir en arrière

`nixos-rebuild switch --rollback` ramène l’ancien programme, pas les anciennes données. Si la nouvelle version avait changé la base, l’ancienne ne démarre pas, et ne change rien. Le journal dit `database version … is newer than supported version …` :

```sh
journalctl -u bosco -n 20
```

Restaurez la sauvegarde `backup-…-before-…`, comme ci-dessus. Ce qui s’est passé depuis est perdu.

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
