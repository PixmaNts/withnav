# Bosco on NixOS, proven in virtual machines.
{ pkgs, module }:
let
  inherit (pkgs) lib;
  machines =
    test:
    pkgs.testers.runNixOSTest {
      imports = [ test ];
      defaults.imports = [
        module
        ./common.nix
      ];
    };
in
{
  bosco-service = machines ./service.nix;
  bosco-caddy = machines ./caddy.nix;
  bosco-authelia = machines ./authelia.nix;
  bosco-no-authentication = machines ./no-authentication.nix;
  bosco-options = import ./options.nix { inherit lib module pkgs; };
}
