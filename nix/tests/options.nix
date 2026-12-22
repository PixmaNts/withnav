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
      ] (lib.all (one: one.assertion || !lib.hasInfix "services.bosco" one.message) config.assertions)
    )).value;
  secret = "${pkgs.writeText "secret" "x"}";
  expected = {
    "a key outside the store" = accepted { vaultKeyFile = "/run/secrets/key"; };
    "no key in the store" = !accepted { vaultKeyFile = secret; };
    "no key given as a path literal" = !accepted { vaultKeyFile = ./options.nix; };
    "no variables in the store" = !accepted { environmentFile = secret; };
    "no variables given as a path literal" = !accepted { environmentFile = ./options.nix; };
    "a credential outside the store" = accepted { credentials.host-token = "/run/secrets/token"; };
    "no credential in the store" = !accepted { credentials.host-token = secret; };
    "no credential systemd cannot load" = !accepted { credentials.host-token = "/run/the token"; };
    "the vault's key only by its own option" =
      !accepted { credentials.vault-key = "/run/secrets/key"; };
  };
  failed = lib.attrNames (lib.filterAttrs (_: ok: !ok) expected);
in
assert lib.assertMsg (failed == [ ]) "services.bosco: ${lib.concatStringsSep "; " failed}";
pkgs.runCommand "bosco-options" { } "touch $out"
