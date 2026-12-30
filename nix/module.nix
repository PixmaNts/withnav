# `services.bosco`: the personal assistant as a system service.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib)
    escapeShellArg
    escapeShellArgs
    literalExpression
    mkEnableOption
    mkIf
    mkOption
    optional
    optionalAttrs
    optionalString
    optionals
    types
    ;
  cfg = config.services.bosco;

  user = "bosco";
  bosco = lib.getExe cfg.package;

  listen = "${
    if lib.hasInfix ":" cfg.listenAddress then "[${cfg.listenAddress}]" else cfg.listenAddress
  }:${toString cfg.port}";
  # Where the owner's browser opens the page, for the link of `bosco pair`.
  address = if cfg.publicUrl != null then cfg.publicUrl else "http://${listen}";

  backups = "${cfg.stateDir}/backups";
  # The file the previous start left: the version it ran.
  versionFile = "${cfg.stateDir}/.version";
  vaultKeyCopy = "/run/bosco/vault.key";

  # A path that systemd, systemd-tmpfiles and the shell all read as it is written. Each has its own
  # quoting, and a path one of them misreads names another folder, whose owner would then change.
  plainPath =
    lib.types.addCheck types.externalPath (
      path:
      !lib.any (character: lib.hasInfix character path) [
        "%"
        "\""
        "'"
        "\\"
        ":"
        "$"
        "\n"
      ]
      && !lib.any (
        part:
        lib.elem part [
          ""
          "."
          ".."
        ]
      ) (lib.tail (lib.splitString "/" path))
    )
    // {
      description = "absolute path outside the Nix store, with no `..`, no slash at the end and none of the characters % \" ' \\ : $";
    };
  # The settings of a unit that take a list split it at spaces.
  unitWord = path: ''"${path}"'';

  within = folder: path: path == folder || lib.hasPrefix "${folder}/" path;
  secretFiles =
    lib.attrValues cfg.credentials
    ++ optional (cfg.vaultKeyFile != null) cfg.vaultKeyFile
    ++ optional (cfg.environmentFile != null) cfg.environmentFile;

  serve = [
    bosco
    "--home"
    cfg.stateDir
    "serve"
    "--listen"
    listen
  ]
  ++ optionals (cfg.publicUrl != null) [
    "--public-origin"
    cfg.publicUrl
  ]
  ++ lib.concatMap (proxy: [
    "--trusted-proxy"
    proxy
  ]) cfg.trustedProxies
  ++ optional cfg.dangerouslyDisableAuthentication "--dangerously-disable-authentication"
  ++ cfg.extraArgs;

  start = pkgs.writeShellScript "bosco-start" ''
    set -eu
    ${optionalString (cfg.vaultKeyFile != null) ''
      # systemd leaves a credential to root and opens it to the service with an access rule, which
      # the mode shows as 0440. The vault takes only an owner-only key, so it is given a copy, in
      # memory, gone when the service stops.
      install -m 0400 "$CREDENTIALS_DIRECTORY/vault-key-file" ${vaultKeyCopy}
      export BOSCO_VAULT_KEY_FILE=${vaultKeyCopy}
    ''}
    # The program wants a token for the programs that read its health. When none is configured,
    # nobody needs to know it: a new one at each start.
    if [ -z "''${BOSCO_TOKEN-}" ]; then
      BOSCO_TOKEN=$(head -c 32 /dev/urandom | od -An -v -tx1 | tr -d ' \n')
      export BOSCO_TOKEN
    fi
    ${optionalString cfg.backupBeforeUpgrade ''
      previous=$(cat ${escapeShellArg versionFile} 2>/dev/null || true)
      if [ -n "$previous" ] && [ "$previous" != ${escapeShellArg cfg.package.version} ]; then
        name=backup-$(date -u +%Y%m%d-%H%M%S)-before-${
          lib.replaceStrings [ "." ] [ "-" ] cfg.package.version
        }
        echo "version $previous becomes ${cfg.package.version}: writing the backup $name first"
        # Without room for a copy Bosco still starts: its own upgrade of the database keeps
        # the previous file beside it.
        mkdir -p -m 0700 ${escapeShellArg backups} && ${bosco} --home ${escapeShellArg cfg.stateDir} backup ${escapeShellArg backups}/"$name" ||
          echo "warning: the backup before the new version failed; starting without it" >&2
      fi
    ''}
    echo ${escapeShellArg cfg.package.version} > ${escapeShellArg versionFile}
    exec ${escapeShellArgs serve}
  '';

  # `bosco` on the system's path: the program, as the service's user and on the service's files.
  command = pkgs.writeShellScriptBin "bosco" ''
    set -eu
    as_user=()
    if [ "$(${pkgs.coreutils}/bin/id -u)" = 0 ]; then
      as_user=(${pkgs.util-linux}/bin/setpriv --reuid=${user} --regid=${user} --init-groups --)
    elif [ "$(${pkgs.coreutils}/bin/id -un)" != ${user} ]; then
      {
        echo "bosco: the files of this service belong to the user ${user}; only root can act for it."
        echo "Run the same command as root, for example:"
        printf '  sudo bosco'
        [ $# = 0 ] || printf ' %q' "$@"
        echo
      } >&2
      exit 1
    fi
    if [ "''${1-}" = pair ]; then
      case " $* " in
        *" --url"* | *" --revoke-all "*) ;;
        *) set -- "$@" --url ${escapeShellArg address} ;;
      esac
    fi
    umask 077
    # Nothing of the caller's environment: its folders and its keys are not the service's.
    exec "''${as_user[@]}" ${pkgs.coreutils}/bin/env -i ${
      escapeShellArgs (
        [
          "HOME=${cfg.stateDir}"
          "PATH=${lib.makeBinPath config.systemd.services.bosco.path}"
        ]
        ++ optional (cfg.vaultKeyFile != null) "BOSCO_VAULT_KEY_FILE=${vaultKeyCopy}"
      )
    } LANG="''${LANG-}" TERM="''${TERM-}" ${bosco} --home ${escapeShellArg cfg.stateDir} "$@"
  '';
in
{
  options.services.bosco = {
    enable = mkEnableOption "Bosco, a self-hosted personal assistant";

    package = mkOption {
      type = types.package;
      defaultText = literalExpression "withnav.packages.\${system}.bosco";
      description = "The Bosco package to run.";
    };

    listenAddress = mkOption {
      type = types.str;
      default = "127.0.0.1";
      example = "100.64.0.7";
      description = ''
        The address to listen on. Keep the default behind a proxy on the same machine. This does not
        open the firewall.
      '';
    };

    port = mkOption {
      type = types.port;
      default = 8711;
      description = "The port to listen on.";
    };

    publicUrl = mkOption {
      type = types.nullOr (types.strMatching "https?://[^/[:space:]]+");
      default = null;
      example = "https://bosco.example.com";
      description = ''
        The address browsers open when an HTTPS proxy stands in front, without a slash at the end.
        Bosco then accepts changes from this address only. With `null`, the page can set it, in
        Administration; `bosco pair` then needs it too, with `--url`.
      '';
    };

    trustedProxies = mkOption {
      type = types.listOf types.str;
      default = [ ];
      example = [ "127.0.0.1" ];
      description = ''
        The addresses, or the CIDR ranges, that proxies connect from. What they say of a browser, its
        address and whether it came over HTTPS, is believed; from anyone else it is ignored.
      '';
    };

    stateDir = mkOption {
      type = plainPath;
      default = "/var/lib/bosco";
      description = ''
        The folder that holds everything Bosco keeps: its configuration, which the page writes, its
        data, the folders of its personas and its backups. Only the service's user can read it.
      '';
    };

    backupDir = mkOption {
      type = types.nullOr plainPath;
      default = null;
      example = "/mnt/backup/bosco";
      description = ''
        The folder the backups go to, for example on another disk; `null` leaves them in the folder
        `backups` of {option}`services.bosco.stateDir`. Give Bosco a folder of its own: it becomes
        private to the user `bosco`. Backups made before a change of this option stay where they
        are. On a file system without Unix owners, the user `bosco` must be able to
        write in it.
      '';
    };

    backupBeforeUpgrade = mkOption {
      type = types.bool;
      default = true;
      description = ''
        Whether to write a backup before another version of Bosco starts for the first time. It is
        listed with the others on the page, and never deleted by itself. If it cannot be written,
        Bosco starts all the same and the journal says so.
      '';
    };

    vaultKeyFile = mkOption {
      type = types.nullOr plainPath;
      default = null;
      example = "/var/lib/secrets/bosco-vault.key";
      description = ''
        The file that holds the key of the secrets vault: 32 random bytes, readable by root. Without
        it the vault is locked: the page can keep no secret, and no identity provider can be set.
        Keep a copy elsewhere: no backup holds it, and no secret can be read without it.
      '';
    };

    environmentFile = mkOption {
      type = types.nullOr plainPath;
      default = null;
      example = "/run/secrets/bosco.env";
      description = ''
        A file of `NAME=value` lines given to the service, as in {manpage}`systemd.exec(5)`: the keys
        of model providers, under the names their connections use.
      '';
    };

    credentials = mkOption {
      type = types.attrsOf plainPath;
      default = { };
      example = {
        OPENROUTER_API_KEY = "/run/secrets/openrouter";
        telegram-bot-token = "/run/secrets/bosco-telegram";
      };
      description = ''
        Files that each hold one secret, given to the service as systemd credentials. The name is
        that of a provider's key, as its connection uses it and read when the service starts after
        that connection was saved; `telegram-bot-token`; or `host-token` for
        the token of the programs that read Bosco's health. Each wins over the same value in
        {option}`services.bosco.environmentFile`.
      '';
    };

    extraPackages = mkOption {
      type = types.listOf types.package;
      default = [ ];
      example = literalExpression "[ pkgs.nodejs pkgs.uv pkgs.python3 ]";
      description = ''
        Packages whose programs the shell of the personas and the MCP servers find, in addition to
        Git, ssh, ripgrep and the usual tools.
      '';
    };

    readWritePaths = mkOption {
      type = types.listOf plainPath;
      default = [ ];
      example = [ "/home/alice/notes" ];
      description = ''
        Existing folders outside {option}`services.bosco.stateDir` that personas may work in. The rest
        of the system is read-only for them and `/home` is hidden. The rights of the files still
        apply: the user `bosco` must have access.
      '';
    };

    dangerouslyDisableAuthentication = mkOption {
      type = types.bool;
      default = false;
      description = ''
        **Dangerous.** Whether to let anyone in without a link, a password or an identity provider.
        Whoever reaches the address then controls Bosco entirely: its conversations, its files, its
        tools, its shell and its keys. The only sensible case is that something in front already asks
        for a login, or a private network with nobody else on it. Any program of this machine gets in
        as well.
      '';
    };

    extraArgs = mkOption {
      type = types.listOf types.str;
      default = [ ];
      description = "More arguments for `bosco serve`. Everyone on the machine can read them.";
    };
  };

  config = mkIf cfg.enable {
    assertions = [
      {
        assertion = !(cfg.credentials ? vault-key || cfg.credentials ? vault-key-file);
        message = "services.bosco.credentials cannot hold the vault's key: use services.bosco.vaultKeyFile.";
      }
      {
        assertion = lib.all (name: builtins.match "[A-Za-z0-9_.-]+" name != null) (
          lib.attrNames cfg.credentials
        );
        message = "services.bosco.credentials: a name has only letters, digits and _ . -";
      }
      {
        assertion =
          !lib.any (
            path: within cfg.stateDir path || (cfg.backupDir != null && within cfg.backupDir path)
          ) secretFiles;
        message = "services.bosco: a secret's file must be outside stateDir and backupDir, which backups copy or hold.";
      }
      {
        assertion =
          cfg.backupDir == null || !(within cfg.stateDir cfg.backupDir || within cfg.backupDir cfg.stateDir);
        message = "services.bosco.backupDir must be neither inside stateDir nor around it.";
      }
      {
        # systemd 260 then starts nothing and only says "Failed to deserialize: Invalid argument".
        assertion =
          !lib.any (lib.hasInfix " ") (
            lib.attrValues cfg.credentials ++ optional (cfg.vaultKeyFile != null) cfg.vaultKeyFile
          );
        message = "services.bosco.vaultKeyFile and services.bosco.credentials: systemd loads no file whose path has a space.";
      }
    ];

    warnings = optional cfg.dangerouslyDisableAuthentication ''
      services.bosco.dangerouslyDisableAuthentication is on: whoever reaches ${address} (or http://${listen}) controls Bosco, its tools, its files and its secrets. Something in front of it must already ask for a login.
    '';

    environment.systemPackages = [ command ];

    users.users.${user} = {
      isSystemUser = true;
      group = user;
      home = cfg.stateDir;
      description = "Bosco, the personal assistant";
    };
    users.groups.${user} = { };

    systemd.tmpfiles.settings."10-bosco" =
      let
        private.d = {
          mode = "0700";
          inherit user;
          group = user;
        };
      in
      {
        ${cfg.stateDir} = private;
      }
      // optionalAttrs (cfg.backupDir != null) {
        ${cfg.backupDir} = private;
        # Where it is mounted for the service.
        ${backups} = private;
      };

    systemd.services.bosco = {
      description = "Bosco, the personal assistant";
      wantedBy = [ "multi-user.target" ];
      wants = [ "network-online.target" ];
      after = [ "network-online.target" ];
      unitConfig.RequiresMountsFor = map unitWord (
        [ cfg.stateDir ] ++ optional (cfg.backupDir != null) cfg.backupDir ++ cfg.readWritePaths
      );
      # A private address may appear long after the boot (a VPN): never give up, but slow down.
      startLimitIntervalSec = 0;
      path = [
        pkgs.bash
        pkgs.coreutils
        pkgs.git
        pkgs.openssh
        pkgs.ripgrep
      ]
      ++ cfg.extraPackages;

      serviceConfig = {
        Type = "exec";
        ExecStart = start;
        User = user;
        Group = user;
        WorkingDirectory = cfg.stateDir;
        RuntimeDirectory = "bosco";
        RuntimeDirectoryMode = "0700";
        EnvironmentFile = optional (cfg.environmentFile != null) cfg.environmentFile;
        LoadCredential =
          optional (cfg.vaultKeyFile != null) "vault-key-file:${cfg.vaultKeyFile}"
          ++ lib.mapAttrsToList (name: file: "${name}:${file}") cfg.credentials;
        Restart = "on-failure";
        RestartSec = 5;
        RestartSteps = 6;
        RestartMaxDelaySec = "5min";

        # Personas run programs: a shell, interpreters, MCP servers, a headless browser. So nothing
        # here forbids the network, user namespaces or memory both writable and executable.
        ProtectSystem = "strict";
        ProtectHome = "tmpfs";
        BindPaths = [
          (unitWord cfg.stateDir)
        ]
        ++ optional (cfg.backupDir != null) (unitWord "${cfg.backupDir}:${backups}")
        ++ map unitWord cfg.readWritePaths;
        PrivateTmp = true;
        PrivateDevices = true;
        ProtectProc = "invisible";
        ProtectClock = true;
        ProtectControlGroups = true;
        ProtectHostname = true;
        ProtectKernelLogs = true;
        ProtectKernelModules = true;
        ProtectKernelTunables = true;
        NoNewPrivileges = true;
        CapabilityBoundingSet = "";
        AmbientCapabilities = "";
        RestrictSUIDSGID = true;
        RestrictRealtime = true;
        RestrictAddressFamilies = [
          "AF_UNIX"
          "AF_INET"
          "AF_INET6"
          "AF_NETLINK"
        ];
        LockPersonality = true;
        RemoveIPC = true;
        SystemCallArchitectures = "native";
        SystemCallFilter = [
          "~@clock @cpu-emulation @module @obsolete @raw-io @reboot @swap"
        ];
        SystemCallErrorNumber = "EPERM";
      };
    };
  };
}
