# Without authentication: the warnings, and the names that are still refused.
{ ... }:
{
  name = "bosco-no-authentication";

  nodes.machine = {
    services.bosco = {
      enable = true;
      publicUrl = "https://bosco.example.test";
      dangerouslyDisableAuthentication = true;
    };
  };

  testScript =
    { nodes, ... }:
    ''
      import json

      URL = "http://127.0.0.1:8711"


      def status(host, route="tasks"):
          return machine.succeed(
              f"curl -s -o /dev/null -w '%{{http_code}}' -H 'Host: {host}' {URL}/api/v1/{route}"
          )


      with subtest("the evaluation of the system warns"):
          warnings = json.loads(${builtins.toJSON (builtins.toJSON nodes.machine.warnings)})
          said = [w for w in warnings if "dangerouslyDisableAuthentication is on" in w]
          t.assertEqual(len(said), 1, warnings)
          t.assertIn("https://bosco.example.test", said[0])

      machine.wait_for_unit("bosco.service")
      machine.wait_until_succeeds(f"curl -sf {URL}/api/v1/health", timeout=60)

      with subtest("the log and the health say it"):
          t.assertIn("AUTHENTICATION IS OFF", machine.succeed("journalctl -u bosco"))
          t.assertIn("authentication is off", machine.succeed("bosco pair 2>&1"))
          report = machine.succeed("bosco health 2>&1")
          t.assertIn("AUTHENTICATION IS OFF", report)

      with subtest("anyone is served, under its own names only"):
          t.assertEqual(status("127.0.0.1:8711"), "200")
          t.assertEqual(status("localhost:8711"), "200")
          t.assertEqual(status("bosco.example.test"), "200")
          t.assertEqual(status("other.example.test"), "403")
          t.assertEqual(status("other.example.test", "health"), "403")
    '';
}
