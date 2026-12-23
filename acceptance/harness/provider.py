"""An OpenID Connect provider on loopback over plain HTTP, its tokens signed with `openssl`.

It knows one confidential client and the callback addresses registered for it, and refuses what a
real provider refuses: another client or secret, another callback address, a code used twice, a
missing, short or wrong PKCE verifier, a parameter given twice. Its authorization page has one button per identity.

Its address says `localhost` while the assistant's says `127.0.0.1`, so that the browser comes back
from another site, as it does from a real provider.
"""

import base64
import hashlib
import html
import http.server
import json
import re
import secrets
import subprocess
import threading
import time
import urllib.parse

CLIENT = "bosco-acceptance"
SECRET = "synthetic-acceptance-client-secret"
# The identity the owner links, and another account of the same provider.
OWNER = "Alice"
OTHER = "Bruno"


def encoded(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


class Provider:
    """`callbacks` is what the owner registered; `requests` what was received, `errors` what a
    real provider would have refused."""

    def __init__(self, folder):
        self.callbacks = []
        self.requests = []
        self.errors = []
        self._asked = {}
        self._codes = {}
        self._key = folder / "provider.key"
        self._openssl("genrsa", "-out", str(self._key), "2048")
        modulus = self._openssl("rsa", "-in", str(self._key), "-noout", "-modulus")
        self._modulus = bytes.fromhex(modulus.decode().strip().split("=")[1])
        self.server = None
        self.port = 0
        self.start()
        self.url = f"http://localhost:{self.port}"

    def _openssl(self, *arguments, data=None):
        command = ["openssl", *arguments]
        done = subprocess.run(command, input=data, check=True, capture_output=True, timeout=30)
        return done.stdout

    def start(self):
        """Listens, on the same port as before after a `stop`."""
        provider = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def serve(self):
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0)).decode()
                path, _, query = self.path.partition("?")
                pairs = urllib.parse.parse_qsl(body or query)
                sent = dict(pairs)
                provider.requests.append(f"{self.command} {path}")
                try:
                    if len(sent) != len(pairs):
                        raise ValueError("a parameter is given twice")
                    if (self.command == "POST") != (path == "/token"):
                        raise ValueError(f"unexpected {self.command}")
                    status, headers, answer = provider.answer(path, self.headers, sent)
                except Exception as error:  # noqa: BLE001 - reported by the journey
                    provider.errors.append(f"provider, {path}: {type(error).__name__}: {error}")
                    status, headers, answer = 400, {}, b'{"error":"invalid_request"}'
                try:
                    self.send_response(status)
                    for name, value in headers.items():
                        self.send_header(name, value)
                    self.send_header("Content-Length", str(len(answer)))
                    self.end_headers()
                    self.wfile.write(answer)
                except OSError:
                    pass  # The caller hung up.

            do_GET = do_POST = serve

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", self.port), Handler)
        self.server.daemon_threads = True
        self.port = self.server.server_port
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def stop(self):
        """Nothing answers at this address any more."""
        if self.server:
            self.server.shutdown()
            self.server.server_close()
            self.server = None

    close = stop

    def answer(self, path, headers, sent):
        if path == "/.well-known/openid-configuration":
            return self._json(
                {
                    "issuer": self.url,
                    "authorization_endpoint": f"{self.url}/authorize",
                    "token_endpoint": f"{self.url}/token",
                    "jwks_uri": f"{self.url}/keys",
                    "response_types_supported": ["code"],
                    "subject_types_supported": ["public"],
                    "id_token_signing_alg_values_supported": ["RS256"],
                }
            )
        if path == "/keys":
            key = {"kty": "RSA", "use": "sig", "alg": "RS256", "kid": "acceptance", "e": "AQAB"}
            return self._json({"keys": [{**key, "n": encoded(self._modulus)}]})
        if path == "/authorize":
            return self._page(sent)
        if path == "/accept":
            return self._accept(sent)
        if path == "/token":
            return self._token(headers, sent)
        if path == "/favicon.ico":
            return 204, {}, b""
        raise ValueError("unexpected path")

    def _json(self, value):
        return 200, {"Content-Type": "application/json"}, json.dumps(value).encode()

    def _page(self, asked):
        expected = {"client_id": CLIENT, "response_type": "code", "code_challenge_method": "S256"}
        wrong = [name for name, value in expected.items() if asked.get(name) != value]
        wrong += [name for name in ("state", "nonce", "code_challenge") if not asked.get(name)]
        if asked.get("scope") != "openid":
            wrong.append("scope")
        if asked.get("redirect_uri") not in self.callbacks:
            wrong.append(f"redirect_uri {asked.get('redirect_uri')}")
        if wrong:
            raise ValueError(f"authorization refused, wrong or missing: {wrong}")
        number = secrets.token_urlsafe(8)
        self._asked[number] = asked
        buttons = "".join(
            f'<button name="who" value="{html.escape(who)}">Accepter en tant que {who}</button>'
            for who in (OWNER, OTHER)
        )
        page = (
            '<!doctype html><meta charset="utf-8"><title>Fournisseur d’essai</title>'
            f'<form action="/accept"><input type="hidden" name="request" value="{number}">'
            f"{buttons}</form>"
        )
        return 200, {"Content-Type": "text/html; charset=utf-8"}, page.encode()

    def _accept(self, sent):
        asked = self._asked.pop(sent["request"])
        code = secrets.token_urlsafe(24)
        self._codes[code] = {**asked, "who": sent["who"]}
        back = urllib.parse.urlencode({"code": code, "state": asked["state"]})
        return 302, {"Location": f"{asked['redirect_uri']}?{back}"}, b""

    def _token(self, headers, sent):
        basic = "Basic " + base64.b64encode(f"{CLIENT}:{SECRET}".encode()).decode()
        if headers.get("Authorization") != basic:
            raise ValueError("token asked without the client's identifier and secret")
        if headers.get("Content-Type") != "application/x-www-form-urlencoded":
            raise ValueError(f"token asked with {headers.get('Content-Type')}")
        if not re.fullmatch(r"[A-Za-z0-9._~-]{43,128}", sent.get("code_verifier", "")):
            raise ValueError("a PKCE verifier has 43 to 128 letters, digits and -._~")
        if sent.get("grant_type") != "authorization_code":
            raise ValueError(f"grant_type {sent.get('grant_type')}")
        grant = self._codes.pop(sent["code"])
        challenge = encoded(hashlib.sha256(sent["code_verifier"].encode()).digest())
        if challenge != grant["code_challenge"]:
            raise ValueError("the PKCE verifier does not match the challenge")
        if sent.get("redirect_uri") != grant["redirect_uri"]:
            raise ValueError("another callback address than the one authorized")
        now = int(time.time())
        claims = {
            "iss": self.url,
            "sub": grant["who"],
            "aud": CLIENT,
            "iat": now,
            "exp": now + 300,
            "nonce": grant["nonce"],
        }
        header = {"alg": "RS256", "kid": "acceptance"}
        signed = ".".join(encoded(json.dumps(part).encode()) for part in (header, claims))
        signature = self._openssl("dgst", "-sha256", "-sign", str(self._key), data=signed.encode())
        answer = {"access_token": "unused", "token_type": "Bearer"}
        return self._json({**answer, "id_token": f"{signed}.{encoded(signature)}"})
