"""A small HTTPS reverse proxy on loopback, with a certificate made at run time.

It passes the browser's `Host` on, replaces `X-Forwarded-For` and `X-Forwarded-Proto` with what it
saw, and forwards an answer piece by piece as it arrives, so that a stream stays a stream.

Every peer is on loopback here, so the proxy announces a documentation address as the browser's:
the only way to tell it apart from its own.
"""

import http.client
import http.server
import shutil
import ssl
import subprocess
import threading

BROWSER_ADDRESS = "203.0.113.7"
# Said by the proxy itself, whatever a client sent.
REPLACED = {"connection", "x-forwarded-for", "x-forwarded-proto", "forwarded"}


def missing():
    return None if shutil.which("openssl") else "no openssl on PATH to make the certificate"


class Proxy:
    """Listens on a free port at once; `upstream` is set to the assistant's port once known."""

    def __init__(self, folder):
        self.errors = []
        self.upstream = None
        self.certificate = folder / "proxy.pem"
        key = folder / "proxy.key"
        subprocess.run(
            [
                *("openssl", "req", "-x509", "-newkey", "ec", "-nodes", "-days", "1"),
                *("-pkeyopt", "ec_paramgen_curve:prime256v1", "-subj", "/CN=127.0.0.1"),
                *("-addext", "subjectAltName=IP:127.0.0.1"),
                *("-keyout", str(key), "-out", str(self.certificate)),
            ],
            check=True,
            capture_output=True,
            timeout=30,
        )
        proxy = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def forward(self):
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                headers = {k: v for k, v in self.headers.items() if k.lower() not in REPLACED}
                headers["X-Forwarded-For"] = BROWSER_ADDRESS
                headers["X-Forwarded-Proto"] = "https"
                upstream = http.client.HTTPConnection("127.0.0.1", proxy.upstream, timeout=60)
                try:
                    upstream.request(self.command, self.path, body or None, headers)
                    answer = upstream.getresponse()
                    self.send_response_only(answer.status, answer.reason)
                    for name, value in answer.getheaders():
                        if name.lower() not in ("connection", "transfer-encoding"):
                            self.send_header(name, value)
                    # HTTP/1.0: the end of the answer is the end of the connection.
                    self.end_headers()
                    while piece := answer.read1(65536):
                        self.wfile.write(piece)
                        self.wfile.flush()
                except (BrokenPipeError, ConnectionResetError, ssl.SSLError):
                    pass  # The browser left, as it does when a page is closed.
                except (OSError, http.client.HTTPException) as error:
                    proxy.errors.append(f"proxy, {self.command} {self.path}: {error}")
                finally:
                    upstream.close()

            do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = forward

        class Server(http.server.ThreadingHTTPServer):
            daemon_threads = True

            def handle_error(self, *_):
                pass  # A client that drops a handshake is not the journey's business.

        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(self.certificate, key)
        self.server = Server(("127.0.0.1", 0), Handler)
        # The handshake happens in the request's own thread, not while accepting.
        self.server.socket = context.wrap_socket(
            self.server.socket, server_side=True, do_handshake_on_connect=False
        )
        self.url = f"https://127.0.0.1:{self.server.server_port}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()
