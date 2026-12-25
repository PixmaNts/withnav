# The service alone: the first link, the vault, what a persona's shell can do, a restart, a reboot, a
# new version, a database from the future and a restore.
{ ... }:
{
  name = "bosco-service";

  nodes.machine =
    { pkgs, ... }:
    {
      test.fakeModel = true;
      # Chromium runs in the persona's shell.
      virtualisation.memorySize = 3072;
      virtualisation.diskSize = 4096;

      services.bosco = {
        enable = true;
        vaultKeyFile = "/var/lib/secrets/vault.key";
        environmentFile = "/var/lib/secrets/bosco.env";
        credentials.host-token = "/var/lib/secrets/host-token";
        backupDir = "/srv/backups/bosco";
        readWritePaths = [ "/home/alice/some notes" ];
        extraPackages = [
          pkgs.acl
          pkgs.chromium
          pkgs.curl
          pkgs.nodejs
          pkgs.python3
          pkgs.util-linux
        ];
      };

      users.users.alice.isNormalUser = true;
      environment.systemPackages = [ pkgs.sqlite ];
      # Made on the machine, as an owner would: nothing of it is in the store.
      systemd.services.make-secrets = {
        wantedBy = [ "multi-user.target" ];
        before = [ "bosco.service" ];
        requiredBy = [ "bosco.service" ];
        serviceConfig.Type = "oneshot";
        serviceConfig.RemainAfterExit = true;
        script = ''
          umask 077
          mkdir -p /var/lib/secrets "/home/alice/some notes"
          cd /var/lib/secrets
          [ -e vault.key ] || head -c 32 /dev/urandom > vault.key
          echo ACCEPTANCE_KEY=synthetic-acceptance-provider-key > bosco.env
          echo a-token-of-the-tests-0123456789abcdef > host-token
          chmod 0755 /home/alice
          chown alice:bosco "/home/alice/some notes"
          chmod 0770 "/home/alice/some notes"
          echo private > /home/alice/private
          chmod 0644 /home/alice/private
        '';
      };

      # What a persona's shell is asked to run.
      environment.etc."probe.sh".text = ''
        can() { if "$@" >/dev/null 2>&1; then echo yes; else echo no; fi; }
        echo "user=$(id -un)"
        echo "home=$HOME"
        echo "root=$PWD"
        echo "own_file=$(can touch here)"
        echo "shared_folder=$(can touch '/home/alice/some notes/from bosco')"
        echo "rest_of_home=$(can ls /home/alice/private)"
        echo "etc=$(can touch /etc/file)"
        echo "sudo=$(can /run/wrappers/bin/sudo -n true)"
        echo "other_processes=$(can ls /proc/1)"
        echo "secrets_folder=$(can ls /var/lib/secrets)"
        echo "tokens_in_environment=$(env | grep -c -e TOKEN -e KEY)"
        echo "network=$(curl -s http://127.0.0.1:8900/)"
        echo "programs=$(can git --version)$(can rg --version)$(can ssh -V)$(can python3 -c 'import ssl')"
        echo "jit=$(node -e 'console.log([1, 2, 3].reduce((a, b) => a + b))')"
        echo "user_namespace=$(unshare --user --map-root-user id -u)"
        echo "letters=$(printf 'é' | wc -m)"
        echo "browser=$(chromium --headless --disable-gpu --dump-dom 'data:text/html,<p>drawn</p>' 2>/tmp/chromium | grep -o drawn || tail -n 3 /tmp/chromium)"
        echo "credential=$(stat -c '%U %a' /run/credentials/bosco.service/host-token)"
        echo "credential_rules=$(getfacl -cpE /run/credentials/bosco.service/host-token | tr '\n' ' ')"
        echo "credential_folder=$(stat -f -c %T /run/credentials/bosco.service)"
      '';
    };

  testScript =
    { nodes, ... }:
    let
      program = nodes.machine.services.bosco.package;
    in
    ''
      import json
      import re

      URL = "http://127.0.0.1:8711"
      HOME = "/var/lib/bosco"
      TOKEN = "a-token-of-the-tests-0123456789abcdef"


      def listening():
          machine.wait_for_unit("bosco.service", timeout=120)
          machine.wait_until_succeeds(f"curl -sf {URL}/api/v1/health", timeout=60)


      def health():
          return json.loads(machine.succeed(
              f"curl -sf -H 'Authorization: Bearer {TOKEN}' {URL}/api/v1/health/detail"
          ))


      def call(method, route, body=None):
          words = f"bosco-client {method} {URL} {route}"
          return json.loads(machine.succeed(words if body is None else f"{words} '{json.dumps(body)}'"))


      def with_curl(options, route):
          return machine.succeed(
              f"curl -sS -o /tmp/answer -w '%{{http_code}}' {options} "
              f"-H 'Origin: {URL}' -H 'X-Assistant-Request: 1' {URL}/api/v1/{route}"
          )


      machine.start()
      listening()

      with subtest("the worker of the workflows is beside the program"):
          machine.succeed("test -x ${program}/bin/bosco-n1-worker")

      with subtest("the state is private and the page's own file is not written"):
          t.assertEqual(machine.succeed(f"stat -c '%U %a' {HOME}").strip(), "bosco 700")
          t.assertEqual(machine.succeed(f"find {HOME}/config -name '*.json' ! -name persona-defaults.json"), "")

      with subtest("the first link: refused to a user, given to root, good for one browser"):
          code, said = machine.execute("runuser -u alice -- bosco pair 2>&1")
          t.assertEqual(code, 1)
          t.assertIn("sudo bosco pair", said)
          printed = machine.succeed("bosco pair")
          found = re.search(rf"open {URL}/#pair=(\S+)", printed)
          assert found, printed
          body = json.dumps({"code": found[1]})
          pair = f"-c /root/jar -H 'Content-Type: application/json' -d '{body}'"
          t.assertEqual(with_curl(pair, "pair/exchange"), "204")
          t.assertEqual(with_curl("-b /root/jar", "admin/devices"), "200")
          t.assertEqual(with_curl("", "admin/devices"), "401")
          t.assertEqual(with_curl(pair.replace("root/jar", "tmp/other"), "pair/exchange"), "401")

      with subtest("the vault opens with the key given to the service"):
          t.assertEqual(health()["vault"]["state"], "unlocked")
          secret = "-b /root/jar -X PUT -H 'Content-Type: application/json' -d '{\"value\": \"zq-secret-value\"}'"
          t.assertEqual(with_curl(secret, "admin/secrets/one"), "204")
          t.assertIn("unlocked", machine.succeed("bosco vault status"))
          machine.fail(f"grep -raq zq-secret-value {HOME}/config")

      with subtest("a build of Nix offers no update"):
          t.assertEqual(with_curl("-b /root/jar", "admin/update"), "200")
          update = json.loads(machine.succeed("cat /tmp/answer"))
          t.assertEqual(update["channel"]["reason"], "nix_package")
          t.assertEqual(update["current"], "${program.version}")
          t.assertFalse(update["available"])

      with subtest("a persona's shell does its work, and no more"):
          machine.succeed("systemctl stop bosco")
          machine.succeed(f"runuser -u bosco -- bosco-client configure {HOME}")
          machine.succeed("systemctl start bosco")
          listening()
          machine.wait_for_open_port(8900)
          machine.succeed(f"bosco-client pair {URL} $(bosco pair | sed -n 's/^open //p')")
          answer = json.loads(machine.succeed(f"bosco-client shell {URL} 'bash /etc/probe.sh'"))
          t.assertEqual(answer["asked"], ["bash"])
          text = json.dumps(answer["result"], ensure_ascii=False)
          machine.log(text)
          seen = dict(re.findall(r"(\w+)=(.*?)\\n", text))
          t.assertEqual(
              {name: seen.get(name) for name in seen if not name.startswith("credential")},
              {
                  "user": "bosco",
                  "home": HOME,
                  "root": f"{HOME}/personas/coordinator",
                  "own_file": "yes",
                  "shared_folder": "yes",
                  "rest_of_home": "no",
                  "etc": "no",
                  "sudo": "no",
                  "other_processes": "no",
                  "secrets_folder": "no",
                  "tokens_in_environment": "0",
                  "network": "reached",
                  "programs": "yesyesyesyes",
                  "jit": "6",
                  "user_namespace": "0",
                  "letters": "1",
                  "browser": "drawn",
              },
          )
          machine.succeed("test -e '/home/alice/some notes/from bosco'")
          t.assertEqual(seen["credential"], "root 440")
          t.assertIn("user:bosco:r-- group::--- mask::r-- other::---", seen["credential_rules"])

      with subtest("what the page writes outlives a restart and a reboot, and so do its browsers"):
          zone = call("GET", "admin/timezone")
          call("PUT", "admin/timezone", {"revision": zone["revision"], "timezone": "Asia/Tokyo"})
          machine.succeed("systemctl restart bosco")
          listening()
          t.assertEqual(with_curl("-b /root/jar", "admin/devices"), "200")
          machine.shutdown()
          machine.start()
          listening()
          t.assertEqual(with_curl("-b /root/jar", "admin/devices"), "200")
          t.assertEqual(call("GET", "admin/timezone")["timezone"], "Asia/Tokyo")
          t.assertEqual([s["name"] for s in call("GET", "admin/secrets")["items"]], ["one"])
          t.assertEqual(health()["vault"]["state"], "unlocked")

      with subtest("another version starts after a backup, in the folder chosen for them"):
          t.assertEqual(call("GET", "admin/backups")["backups"], [])
          machine.succeed(f"echo 0.0.1 > {HOME}/.version && systemctl restart bosco")
          listening()
          (before,) = call("GET", "admin/backups")["backups"]
          t.assertTrue(before["complete"], before)
          t.assertRegex(before["name"], r"^backup-\d{8}-\d{6}-before-")
          machine.succeed(f"test -e /srv/backups/bosco/{before['name']}/manifest.json")
          t.assertEqual(machine.succeed(f"cat {HOME}/.version").strip(), "${program.version}")
          machine.succeed("systemctl restart bosco")
          listening()
          t.assertEqual(len(call("GET", "admin/backups")["backups"]), 1)

      with subtest("an older version refuses the database of a newer one and leaves it alone"):
          engine = f"runuser -u bosco -- sqlite3 {HOME}/data/engine.db"
          machine.succeed("systemctl stop bosco")
          version = machine.succeed(f"{engine} 'PRAGMA user_version'").strip()
          machine.succeed(f"{engine} 'PRAGMA user_version = 9999'")
          # The rows, not the file: SQLite counts there each time it is opened to write.
          kept = machine.succeed(f"{engine} .dump | sha256sum")
          machine.execute("systemctl start bosco")
          machine.wait_until_succeeds(
              "journalctl -u bosco | grep 'database version 9999 is newer than supported'", timeout=30
          )
          machine.fail(f"curl -sf {URL}/api/v1/health")
          machine.succeed("systemctl stop bosco")
          t.assertEqual(machine.succeed(f"{engine} .dump | sha256sum"), kept)
          t.assertEqual(machine.succeed(f"{engine} 'PRAGMA user_version'").strip(), "9999")
          machine.succeed(f"{engine} 'PRAGMA user_version = {version}'")

      with subtest("a backup is restored as the guide says; its browsers must sign in again"):
          machine.succeed(
              f"mv {HOME} {HOME}.before",
              f"install -d -o bosco -g bosco -m 700 {HOME}",
              f"bosco restore /srv/backups/bosco/{before['name']}",
              "systemd-tmpfiles --create --prefix=/var/lib/bosco",
              "systemctl start bosco",
          )
          listening()
          t.assertEqual(with_curl("-b /root/jar", "admin/devices"), "401")
          t.assertEqual(health()["vault"]["state"], "unlocked")
          machine.wait_until_succeeds("bosco pair", timeout=30)
          machine.succeed(f"bosco-client pair {URL} $(bosco pair | sed -n 's/^open //p')")
          t.assertEqual(call("GET", "admin/timezone")["timezone"], "Asia/Tokyo")
          t.assertEqual(len(call("GET", "admin/backups")["backups"]), 1)
    '';
}
