#!/usr/bin/env bash
# Sign an assistant release archive locally with the owner's minisign key.
#
#   scripts/sign-assistant-release.sh <version> <target> <archive> [secret key]
#
# Writes <archive>.minisig next to the archive, with the same trusted comment the release
# workflow uses: "version:<version> target:<target> file:<archive name>". The assistant's
# updater reads the version and target from that comment, which the global signature covers.
#
# Generating the key pair, once:
#
#   minisign -G -p minisign.pub -s ~/.minisign/assistant.key
#
# - minisign.pub replaces crates/assistant/release.pub, which binaries embed at build time.
#   Until it does, builds report "no release key configured" and never offer updates.
# - The secret key and its password never enter the repository. For the release workflow they
#   go into the repository secrets ASSISTANT_MINISIGN_KEY (the secret key file's content) and
#   ASSISTANT_MINISIGN_PASSWORD.
#
# Checking a signature by hand:
#
#   minisign -Vm <archive> -p crates/assistant/release.pub
set -euo pipefail

if [ "$#" -lt 3 ] || [ "$#" -gt 4 ]; then
  sed -n '2,4p' "$0" >&2
  exit 2
fi

version="$1"
target="$2"
archive="$3"
secret_key="${4:-$HOME/.minisign/assistant.key}"

if [ ! -f "$archive" ]; then
  echo "error: no archive at $archive" >&2
  exit 1
fi

# minisign asks for the key's password on the terminal.
minisign -S -s "$secret_key" -m "$archive" \
  -t "version:$version target:$target file:$(basename "$archive")"
echo "wrote $archive.minisig"
