# Signing in with Authelia: Caddy in front of both, and a real browser on a second machine. The secrets
# and the account are made by the commands of the guide, read from its page.
{ lib, ... }:
let
  # Its PBKDF2 digest is in the client's declaration below. Of the tests alone.
  clientSecret = "a-client-secret-of-the-tests";
in
{
  name = "bosco-authelia";

  nodes.server =
    { pkgs, ... }:
    let
      certificates = import ./certificates.nix { inherit pkgs; };
      tls = "tls ${certificates}/server.pem ${certificates}/server.key";
    in
    {
      security.pki.certificateFiles = [ "${certificates}/ca.pem" ];
      networking.hosts."127.0.0.1" = [ "auth.example.test" ];
      networking.firewall.allowedTCPPorts = [ 443 ];

      services.bosco = {
        enable = true;
        publicUrl = "https://bosco.example.test";
        trustedProxies = [ "127.0.0.1" ];
        vaultKeyFile = "/var/lib/secrets/bosco-vault.key";
      };

      services.caddy = {
        enable = true;
        virtualHosts."bosco.example.test".extraConfig = ''
          ${tls}
          reverse_proxy 127.0.0.1:8711
        '';
        virtualHosts."auth.example.test".extraConfig = ''
          ${tls}
          reverse_proxy 127.0.0.1:9091
        '';
      };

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
          log.level = "info";
          ntp.disable_startup_check = true;
          authentication_backend.file.path = "/var/lib/authelia-main/users.yml";
          access_control.default_policy = "one_factor";
          session.cookies = [
            {
              domain = "example.test";
              authelia_url = "https://auth.example.test";
            }
          ];
          storage.local.path = "/var/lib/authelia-main/db.sqlite3";
          notifier.filesystem.filename = "/var/lib/authelia-main/mail.txt";
          identity_providers.oidc.clients = [
            {
              client_id = "bosco";
              client_name = "Bosco";
              client_secret = "$pbkdf2-sha512$310000$Ym9zY28tdGVzdC1zYWx0IQ$JeAnRm1i4ijUyS/wGnwmNbgp.9f9Bu5vjkpUmz2fzLtz6tTUavxOBsvFrx6fJsSZytbBBk.5JvyTSf.1U2CaDw";
              authorization_policy = "one_factor";
              require_pkce = true;
              pkce_challenge_method = "S256";
              redirect_uris = [ "https://bosco.example.test/api/v1/sign-in/oidc/callback" ];
              scopes = [ "openid" ];
              token_endpoint_auth_method = "client_secret_basic";
            }
          ];
        };
      };
      environment.systemPackages = [
        pkgs.authelia
        pkgs.openssl
      ];
      # Nothing is ready at the first start, as for a reader of the guide.
      systemd.services.bosco.wantedBy = lib.mkForce [ ];
    };

  nodes.client =
    { nodes, pkgs, ... }:
    {
      virtualisation.memorySize = 3072;
      networking.hosts.${nodes.server.networking.primaryIPAddress} = [
        "bosco.example.test"
        "auth.example.test"
      ];
      environment.systemPackages = [
        (pkgs.writeShellScriptBin "sign-in" ''
          exec ${pkgs.python3.withPackages (python: [ python.playwright ])}/bin/python \
            ${./sign_in.py} ${pkgs.lib.getExe pkgs.chromium} "$@"
        '')
      ];
    };

  testScript = ''
    import json
    import re

    PAGE = open("${../../book-bosco/en/src/nixos.md}", encoding="utf-8").read()


    def as_the_guide_says(word):
        """Runs the one block of commands of the guide that has `word`."""
        blocks = [b for b in re.findall(r"```sh\n(.*?)```", PAGE, re.S) if word in b]
        assert len(blocks) == 1, (word, blocks)
        server.succeed("cd /root && " + "\n".join(line.strip() for line in blocks[0].splitlines()))


    server.start()
    server.wait_for_unit("caddy.service")

    with subtest("the guide's commands make the vault's key, Authelia's secrets and an account"):
        as_the_guide_says("head -c 32 /dev/urandom")
        as_the_guide_says("authelia-secrets")
        hashed = server.succeed("authelia crypto hash generate argon2 --password password")
        digest = hashed.split("Digest:")[1].strip()
        account = re.search(r"```yaml\n(.*?)```", PAGE, re.S)
        assert account
        lines = [line[3:] for line in account[1].splitlines()]
        users = "\n".join(lines).replace("$argon2id$…", digest)
        users += users[len("users:") :].replace("alice", "mallory")
        server.succeed(f"cat > /root/users.yml <<'EOF'\n{users}\nEOF")
        as_the_guide_says("users.yml")
        server.systemctl("start bosco")

    server.wait_for_unit("bosco.service")
    server.wait_for_unit("authelia-main.service")
    server.wait_until_succeeds("curl -sf https://auth.example.test/api/health", timeout=60)
    server.wait_until_succeeds("curl -sf http://127.0.0.1:8711/api/v1/health", timeout=60)

    # A browser drops what it is loading when an address of its machine appears.
    client.succeed("systemctl start network-online.target")
    link = server.succeed("bosco pair | sed -n 's/^open //p'").strip()
    try:
        said = client.succeed(f"sign-in '{link}' ${clientSecret} 2>&1", timeout=300)
    except Exception:
        client.copy_from_machine("/tmp/failure.png")
        server.log(server.succeed("journalctl -u bosco -u authelia-main | tail -n 40"))
        raise
    seen = json.loads(said.splitlines()[-1])
    client.log(json.dumps(seen))

    t.assertEqual(seen["before"], ["link"])
    t.assertEqual(seen["after"], ["link", "oidc"])
    t.assertEqual(seen["signed_in_with"], "oidc")
    t.assertTrue(seen["mallory_refused"])
    t.assertIn("state: unlocked", server.succeed("bosco vault status"))
    # The secret typed on the page is on the disk only encrypted.
    server.fail("grep -raq ${clientSecret} /var/lib/bosco")
  '';
}
