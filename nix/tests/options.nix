# A secret cannot reach the Nix store through an option: each refuses a file that is already there,
# and a path literal, which Nix would copy there.
{
  lib,
  module,
  pkgs,
}:
let
  accepted =
    settings:
    let
      inherit
        (pkgs.nixos [
          module
          {
            system.stateVersion = lib.trivial.release;
            services.bosco = settings // {
              enable = true;
            };
          }
        ])
        config
        ;
      service = config.systemd.services.bosco.serviceConfig;
    in
    (builtins.tryEval (
      builtins.deepSeq [
        service.LoadCredential
        service.EnvironmentFile
        service.BindPaths
      ] (lib.all (one: one.assertion || !lib.hasInfix "services.bosco" one.message) config.assertions)
    )).value;
  secret = "${pkgs.writeText "secret" "x"}";
  expected = {
    "a key outside the store" = accepted { vaultKeyFile = "/run/secrets/key"; };
    "no key in the store" = !accepted { vaultKeyFile = secret; };
    "no key given as a path literal" = !accepted { vaultKeyFile = ./options.nix; };
    "no variables in the store" = !accepted { environmentFile = secret; };
    "no variables given as a path literal" = !accepted { environmentFile = ./options.nix; };
    "a credential outside the store" = accepted { credentials.OPENROUTER_API_KEY = "/run/secrets/token"; };
    "no credential in the store" = !accepted { credentials.OPENROUTER_API_KEY = secret; };
    "no credential systemd cannot load" = !accepted { credentials.OPENROUTER_API_KEY = "/run/the token"; };
    "the vault's key only by its own option" =
      !accepted { credentials.vault-key = "/run/secrets/key"; };
    "the name of the vault's credential is taken" =
      !accepted { credentials.vault-key-file = "/run/secrets/key"; };
    "no vault key where a backup would copy it" =
      !accepted { vaultKeyFile = "/var/lib/bosco/config/vault.key"; };
    "no variables where a backup would copy them" =
      !accepted { environmentFile = "/var/lib/bosco/data/bosco.env"; };
    "no credential among the backups" =
      !accepted {
        backupDir = "/srv/backups";
        credentials.OPENROUTER_API_KEY = "/srv/backups/token";
      };
    "backups on another disk" = accepted { backupDir = "/srv/backups/bosco"; };
    "no backups inside what they copy" = !accepted { backupDir = "/var/lib/bosco/data/copies"; };
    "no backups around what they copy" = !accepted { backupDir = "/var/lib"; };
    "a folder with a space and an accent" = accepted { readWritePaths = [ "/srv/mes données" ]; };
  }
  // lib.listToAttrs (
    map
      (path: {
        name = "no folder written ${path}";
        value = !accepted { stateDir = path; };
      })
      [
        "/srv/bosco%H"
        "/srv/owner's"
        "/srv/a\"b"
        "/srv/a:b"
        "/srv/a\\b"
        "/srv/a$b"
        "/srv/../etc"
        "/srv/bosco/"
      ]
  );
  failed = lib.attrNames (lib.filterAttrs (_: ok: !ok) expected);
in
assert lib.assertMsg (failed == [ ]) "services.bosco: ${lib.concatStringsSep "; " failed}";
pkgs.runCommand "bosco-options" { } "touch $out"
