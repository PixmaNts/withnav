# What every machine of the tests has: a client of Bosco's page for the test script, and a stand-in
# for a model provider, turned on where a conversation is held.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  harness = lib.fileset.toSource {
    root = ../../acceptance;
    fileset = ../../acceptance/harness;
  };
  client = pkgs.writeShellScriptBin "bosco-client" ''
    export PYTHONPATH=${harness}
    export SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt
    exec ${lib.getExe pkgs.python3} ${./client.py} "$@"
  '';
in
{
  options.test.fakeModel = lib.mkEnableOption "the stand-in for a model provider";

  config = {
    virtualisation.memorySize = lib.mkDefault 2048;
    virtualisation.cores = 2;
    environment.systemPackages = [
      client
      pkgs.jq
    ];
    systemd.services.fake-model = lib.mkIf config.test.fakeModel {
      wantedBy = [ "multi-user.target" ];
      before = [ "bosco.service" ];
      serviceConfig.ExecStart = "${lib.getExe client} model";
      serviceConfig.DynamicUser = true;
      # A dynamic user has no home, and Python 3.13 refuses to guess one.
      environment.HOME = "/tmp";
    };
  };
}
