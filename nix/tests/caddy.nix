# Behind Caddy, reached from another machine with a certificate of the test's own authority.
{ ... }:
{
  name = "bosco-caddy";

  nodes.server =
    { pkgs, ... }:
    let
      certificates = import ./certificates.nix { inherit pkgs; };
    in
    {
      test.fakeModel = true;
      systemd.services.bosco.environment.ACCEPTANCE_KEY = "synthetic-acceptance-provider-key";
      services.bosco = {
        enable = true;
        publicUrl = "https://bosco.example.test";
        trustedProxies = [ "127.0.0.1" ];
      };
      services.caddy = {
        enable = true;
        virtualHosts."bosco.example.test".extraConfig = ''
          tls ${certificates}/server.pem ${certificates}/server.key
          reverse_proxy 127.0.0.1:8711
        '';
      };
      networking.firewall.allowedTCPPorts = [
        443
        8711
      ];
    };

  nodes.client =
    { nodes, pkgs, ... }:
    {
      security.pki.certificateFiles = [ "${import ./certificates.nix { inherit pkgs; }}/ca.pem" ];
      networking.hosts.${nodes.server.networking.primaryIPAddress} = [
        "bosco.example.test"
        "other.example.test"
      ];
    };

  testScript =
    { nodes, ... }:
    ''
      import json
      import re

      URL = "https://bosco.example.test"
      CLIENT = "${nodes.client.networking.primaryIPAddress}"


      def call(method, route, body=None):
          words = f"bosco-client {method} {URL} {route}"
          return json.loads(client.succeed(words if body is None else f"{words} '{json.dumps(body)}'"))


      def paired(options, origin=URL, address=URL):
          """Pairs with a new link and curl: the answer's headers."""
          code = re.search(r"#pair=(\S+)", server.succeed("bosco pair"))
          assert code
          body = json.dumps({"code": code[1]})
          return client.succeed(
              f"curl -sS -D - -o /dev/null {options} -H 'Origin: {origin}' "
              f"-H 'Content-Type: application/json' -d '{body}' {address}/api/v1/pair/exchange"
          )


      server.succeed("true")
      server.systemctl("stop bosco")
      server.succeed("runuser -u bosco -- bosco-client configure /var/lib/bosco")
      server.systemctl("start bosco")
      server.wait_for_unit("caddy.service")
      server.wait_for_open_port(8900)
      server.wait_until_succeeds("curl -sf http://127.0.0.1:8711/api/v1/health", timeout=60)
      client.wait_until_succeeds(f"curl -sf {URL}/api/v1/health", timeout=60)

      with subtest("the log says what is believed, and the link is at the public address"):
          said = server.succeed("journalctl -u bosco")
          t.assertIn(f"public address: {URL}", said)
          t.assertIn("trusted proxies: 127.0.0.1", said)
          link = server.succeed("bosco pair | sed -n 's/^open //p'").strip()
          t.assertTrue(link.startswith(f"{URL}/#pair="), link)

      with subtest("a browser of another machine pairs, seen at its own address"):
          client.succeed(f"bosco-client pair {URL} '{link}'")
          (device,) = call("GET", "admin/devices")["devices"]
          t.assertEqual((device["opened_from"], device["last_from"]), (CLIENT, CLIENT))

      with subtest("the proxy's word on HTTPS is believed: a secure cookie, and a password allowed"):
          headers = paired("")
          t.assertIn(" 204", headers.splitlines()[0])
          t.assertRegex(headers.lower(), r"set-cookie: [^\n]*; secure")
          t.assertTrue(call("GET", "admin/sign-in")["password"]["allowed_here"])

      with subtest("a browser cannot choose its address"):
          before = len(call("GET", "admin/devices")["devices"])
          answer = paired("-H 'X-Forwarded-For: 203.0.113.9' -H 'Forwarded: for=203.0.113.9'")
          t.assertIn(" 204", answer.splitlines()[0])
          devices = call("GET", "admin/devices")["devices"]
          t.assertEqual(len(devices), before + 1)
          t.assertEqual({d["opened_from"] for d in devices}, {CLIENT})

      with subtest("another address is refused, and Bosco is reached only through the proxy"):
          t.assertIn(" 403", paired("", origin="https://other.example.test").splitlines()[0])
          client.fail("curl -sS --max-time 5 http://bosco.example.test:8711/api/v1/health")

      with subtest("a conversation arrives event by event"):
          arrived = json.loads(client.succeed(f"bosco-client count {URL}"))
          client.log(f"pieces at {arrived}")
          t.assertGreaterEqual(len(arrived), 5)
          t.assertGreater(arrived[-1], 2)
          gaps = [later - earlier for earlier, later in zip(arrived, arrived[1:])]
          t.assertGreaterEqual(sum(gap > 0.3 for gap in gaps), 4)
    '';
}
