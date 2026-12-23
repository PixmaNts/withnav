{
  description = "WithNav: the `nav` binary, its VS Code extension, and Bosco, the personal assistant";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      # `overlays.default` adds `withnav` (the `nav` binary), `vscode-withnav` and `bosco` to pkgs.
      # They are built with this flake's own nixpkgs: a NixOS release can carry an older Rust than
      # WithNav needs (NixOS 26.05 has 1.95).
      overlays.default = final: _prev: {
        inherit (self.packages.${final.stdenv.hostPlatform.system}) withnav vscode-withnav bosco;
      };

      packages = forAllSystems (
        pkgs:
        let
          withnav = import ./nix/packages.nix {
            inherit pkgs;
            src = self;
          };
        in
        withnav // { default = withnav.withnav; }
      );

      # `services.bosco`, with this flake's own package.
      nixosModules.bosco =
        { lib, pkgs, ... }:
        {
          imports = [ ./nix/module.nix ];
          services.bosco.package = lib.mkDefault self.packages.${pkgs.stdenv.hostPlatform.system}.bosco;
        };
      nixosModules.default = self.nixosModules.bosco;

      # NixOS virtual machines: they need KVM, no network and no key.
      checks = forAllSystems (
        pkgs:
        import ./nix/tests {
          inherit pkgs;
          module = self.nixosModules.bosco;
        }
      );
    };
}
