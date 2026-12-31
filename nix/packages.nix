# The `nav` binary, the VS Code extension and Bosco, built from this checkout.
{ pkgs, src }:
let
  inherit (pkgs)
    lib
    rustPlatform
    buildNpmPackage
    importNpmLock
    ;
  manifest = lib.importTOML "${src}/Cargo.toml";
  # The root package inherits its version (`version.workspace = true`).
  version = manifest.workspace.package.version;
  rustVersion = manifest.package.rust-version;
in
assert lib.assertMsg (lib.versionAtLeast pkgs.rustc.version rustVersion)
  "WithNav needs Rust ${rustVersion} or later and this nixpkgs has ${pkgs.rustc.version}: do not make its nixpkgs input follow an older one.";
{
  # Single binary `nav`; the language server is `nav lsp`. The WebUI is embedded from the
  # committed `webui/dist`, so no npm build is needed here.
  withnav = rustPlatform.buildRustPackage {
    pname = "withnav";
    inherit version src;
    cargoLock.lockFile = "${src}/Cargo.lock";
    # Several tests call model gateways over the network, which the Nix sandbox forbids.
    doCheck = false;
    meta = {
      description = "Pair-programming agent with a navigator for VS Code";
      mainProgram = "nav";
      platforms = lib.platforms.linux;
    };
  };

  # Bosco and the worker it looks for beside its own file. Its page is embedded from
  # the committed bundle.
  bosco = rustPlatform.buildRustPackage {
    pname = "bosco";
    inherit version;
    # What `bosco --version` says.
    env.BOSCO_PACKAGE_VERSION = version;
    # Only what Cargo reads, so that a change of the module or of a document compiles nothing again.
    src = lib.fileset.toSource {
      root = ../.;
      fileset = lib.fileset.unions [
        ../Cargo.toml
        ../Cargo.lock
        ../build.rs
        ../build_version.rs
        ../crates
        ../src
        ../tools
      ];
    };
    cargoLock.lockFile = ../Cargo.lock;
    cargoBuildFlags = [
      "--package=bosco"
      "--package=bosco-n1-worker"
    ];
    # Several tests need the network or a systemd session, which the Nix sandbox has not.
    doCheck = false;
    meta = {
      description = "Self-hosted personal assistant: personas, tasks, workflows and a web page";
      homepage = "https://withnav.dev";
      license = with lib.licenses; [
        mit
        asl20
      ];
      mainProgram = "bosco";
      platforms = lib.platforms.linux;
    };
  };

  # Laid out like the nixpkgs extensions (share/vscode/extensions/<id>) so Home Manager's
  # programs.vscode.profiles.<name>.extensions can link it.
  vscode-withnav = buildNpmPackage {
    pname = "vscode-withnav";
    inherit version;
    # The side panel is built from webui/src, with webui's packages.
    src = lib.fileset.toSource {
      root = ../.;
      fileset = lib.fileset.unions [
        ../vscode-withnav
        ../webui/src
      ];
    };
    sourceRoot = "source/vscode-withnav";
    preBuild = ''
      chmod u+w ../webui
      ln -s ${importNpmLock.buildNodeModules {
        npmRoot = "${src}/webui";
        inherit (pkgs) nodejs;
        derivationArgs.npmFlags = [ "--ignore-scripts" ];
      }}/node_modules ../webui/node_modules
    '';
    npmDeps = importNpmLock { npmRoot = "${src}/vscode-withnav"; };
    npmConfigHook = importNpmLock.npmConfigHook;
    # keytar (pulled in by vsce, the publishing tool) compiles C against libsecret;
    # the extension itself needs no install script.
    npmFlags = [ "--ignore-scripts" ];
    npmBuildScript = "compile";
    installPhase = ''
      dir=$out/share/vscode/extensions/pixmants.withnav
      mkdir -p $dir
      cp -r package.json out media README.md $dir/
    '';
    passthru = {
      vscodeExtPublisher = "pixmants";
      vscodeExtName = "withnav";
      vscodeExtUniqueId = "pixmants.withnav";
    };
  };
}
