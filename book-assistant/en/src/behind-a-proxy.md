# Put the assistant behind an HTTPS proxy

An HTTPS proxy receives browsers at an address such as `https://assistant.example.com` and passes them on to the assistant. The assistant stays on `127.0.0.1`: nobody reaches it without going through the proxy.

The assistant must know two things:

- its **public address**, the one you type in the browser. It accepts changes only from there;
- the address of its **trusted proxy**. It believes what this proxy says about the browser, and nobody else.

The proxy does not replace signing in: each browser still needs [a link](devices.md), [the password](sign-in.md) or [your identity provider](sign-in.md#sign-in-with-authelia-or-another-provider). Even so, a proxy open to the Internet shows that screen to everyone. A private network remains safer.

## Set up the proxy

Replace `assistant.example.com` with your name, which must already lead to the proxy’s machine. These examples assume that the proxy and the assistant are on the same machine.

### Caddy

Caddy gets the certificate by itself.

```text
assistant.example.com {
    reverse_proxy 127.0.0.1:8711
}
```

### Nginx

Give the paths of your certificate.

```nginx
server {
    listen 443 ssl;
    server_name assistant.example.com;

    ssl_certificate     /etc/letsencrypt/live/assistant.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/assistant.example.com/privkey.pem;

    client_max_body_size 20m;

    location / {
        proxy_pass http://127.0.0.1:8711;
        proxy_set_header Host $http_host;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_set_header X-Forwarded-Proto $scheme;
    }
}
```

Without `client_max_body_size`, Nginx refuses files over 1 MB that you attach to a conversation.

### Traefik

In a file read by the `file` provider. `websecure` is your HTTPS entry point and `letsencrypt` your certificate resolver: use your own names.

```yaml
http:
  routers:
    assistant:
      rule: "Host(`assistant.example.com`)"
      entryPoints: [websecure]
      service: assistant
      tls:
        certResolver: letsencrypt
  services:
    assistant:
      loadBalancer:
        servers:
          - url: "http://127.0.0.1:8711"
```

### Another proxy

It must send three headers to the assistant:

- `Host`, the one the browser asked for. Without it, neither the password nor the identity provider is offered;
- `X-Forwarded-For`, the browser’s address, alone or added at the end of the list received;
- `X-Forwarded-Proto`, `https` when the browser came over HTTPS. It must replace the value the browser sent. Without it, neither the password nor the identity provider is offered.

Caddy and Traefik send them by themselves. The assistant does not read the `Forwarded` header.

The proxy must not buffer answers either, nor cut an answer that stays silent for 15 seconds.

### The proxy is elsewhere

In a container or on another machine, the proxy cannot reach `127.0.0.1`. Make the assistant listen on a private address the proxy can reach, with `--listen`, and put this address in the proxy’s configuration. The trusted proxy is then the address it connects from: that of the other machine, or the range of the container network, for example `172.18.0.0/16`.

## Give the address to the assistant

1. On the assistant’s machine, write the public address and the proxy in the service:

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home install-service --public-origin https://assistant.example.com --trusted-proxy 127.0.0.1 --force
   systemctl --user daemon-reload
   systemctl --user restart withnav-assistant
   ```

2. Pair your browser at the new address:

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair --url https://assistant.example.com
   ```

3. Check what the assistant uses:

   ```sh
   journalctl --user -u withnav-assistant -n 20
   ```

   You must read `public address: https://assistant.example.com` and `trusted proxies: 127.0.0.1`.

An update keeps these options and the address the assistant listens on, and so does `install-service --force`.

### From the page

**« Administration »**, **« Réglages »** (settings), **« Adresse publique »** (public address) sets the same thing, for the next start. What is written in the service wins over the page. To let the page decide again:

```sh
~/assistant-home/bin/current/assistant --home ~/assistant-home install-service --from-settings --force
systemctl --user daemon-reload
systemctl --user restart withnav-assistant
```

## What changes

- The old address, for example `http://127.0.0.1:8711`, no longer accepts changes.
- **« Appareils »** (devices) shows the address each browser was opened from and the last one it was seen at. The assistant keeps both addresses as long as the device is connected, so they are in the backups too.
- The assistant no longer receives [webhook calls](triggers.md#a-program-on-the-machine).

## If it does not work

**« Cette adresse n’est pas acceptée »** (this address is not accepted). The public address is not the browser’s. Compare them: `https`, the name and the port must be the same. The message gives the address received.

**You can no longer open the page.** Go back to the machine’s own address, then correct the setting:

```sh
~/assistant-home/bin/current/assistant --home ~/assistant-home install-service --listen 127.0.0.1:8711 --public-origin http://127.0.0.1:8711 --force
systemctl --user daemon-reload
systemctl --user restart withnav-assistant
~/assistant-home/bin/current/assistant --home ~/assistant-home pair
```

**The page offers neither the password nor the identity provider.** The proxy does not send `Host` or `X-Forwarded-Proto`, or the page is open over `http`. See [what it must send](#another-proxy).

**“warning: a public address is set without a trusted proxy”.** All browsers count as one in the request limit. Add `--trusted-proxy`.

**Answers arrive all at once.** A proxy keeps the answer until its end. Check that your configuration does not ignore `X-Accel-Buffering` and does not buffer answers.

**`install-service` answers “cannot be kept for certain”.** The service file was edited by hand in a way the command cannot read. It changed nothing and shows the line: run it again with the options it asks for.

**You go back to an older version.** Version 0.11 does not know these settings and would not start. Empty them in the page first, then run `install-service --from-settings --force`.

Next: [connect a model](first-start.md).
