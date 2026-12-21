{
  description = "WithNav: the `nav` binary and its VS Code extension";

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
      # `overlays.default` adds `withnav` (the `nav` binary) and `vscode-withnav` to pkgs. They are
      # built with this flake's own nixpkgs: a NixOS release can carry an older Rust than WithNav
      # needs (NixOS 26.05 has 1.95).
      overlays.default = final: _prev: {
        inherit (self.packages.${final.stdenv.hostPlatform.system}) withnav vscode-withnav;
      };

      packages = forAllSystems (
        pkgs:
        let
          withnav = import ./nix/packages.nix { inherit pkgs; src = self; };
        in
        withnav // { default = withnav.withnav; }
      );
    };
}
