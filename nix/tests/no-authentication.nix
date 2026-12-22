# Without authentication: the warnings, and the names that are still refused. Also a restore by the
# guide when the backups stay in the state folder, as they do by default.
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
      import re

      PAGE = open("${../../book-bosco/en/src/nixos.md}", encoding="utf-8").read()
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

      with subtest("a restore by the guide loses none of the backups kept in the state folder"):
          backups = "/var/lib/bosco/backups"
          machine.succeed(
              f"install -d -o bosco -g bosco -m 700 {backups}",
              *(f"bosco backup {backups}/backup-20261222-03000{n}" for n in (1, 2)),
          )
          before = machine.succeed(f"cd {backups} && sha256sum */manifest.json")
          t.assertEqual(before.count("manifest.json"), 2, before)
          name = before.split()[1].split("/")[0]
          blocks = re.findall(r"```sh\n(.*?)```", PAGE, re.S)
          (restore,) = [b for b in blocks if "bosco restore" in b]
          machine.succeed(
              restore.replace(
                  "/mnt/backup/bosco/backup-…", f"/var/lib/bosco.before/backups/{name}"
              )
          )
          machine.wait_until_succeeds(f"curl -sf {URL}/api/v1/health", timeout=60)
          machine.wait_until_succeeds("bosco pair", timeout=30)
          (back,) = [b for b in blocks if "mv -n" in b]
          machine.succeed(back, "rm -r /var/lib/bosco.before")
          t.assertEqual(machine.succeed(f"cd {backups} && sha256sum */manifest.json"), before)
          t.assertEqual(machine.succeed(f"stat -c %U {backups}/{name}").strip(), "bosco")
    '';
}
