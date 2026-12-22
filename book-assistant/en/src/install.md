# Install the assistant

At the end of this page, the assistant runs all the time on your machine. The commands below are for version 0.11.0 on `x86_64`. On `aarch64`, replace this word in the file names.

Everything lives in one folder, `~/assistant-home`. All the commands in this guide name it with `--home`. **Never forget this option**: without it, the program looks for its data elsewhere and does not find it.

## 1. Download the archive

Take the archive whose name starts with `assistant-`, and its signature, from the [releases page](https://github.com/PixmaNts/withnav/releases).

```sh
cd ~
curl -LO https://github.com/PixmaNts/withnav/releases/download/v0.11.0/assistant-0.11.0-x86_64-unknown-linux-musl.tar.gz
curl -LO https://github.com/PixmaNts/withnav/releases/download/v0.11.0/assistant-0.11.0-x86_64-unknown-linux-musl.tar.gz.minisig
```

## 2. Check the signature

Install `minisign` with your system’s package manager, then:

```sh
minisign -Vm assistant-0.11.0-x86_64-unknown-linux-musl.tar.gz -P RWSZh+WDP4xWzggxBg2MWicj0UsxCu0Y8QCN9JvK7YMpPq2rZW6Azih1
```

If the check fails, do not install this archive.

## 3. Unpack

```sh
mkdir -m 700 ~/assistant-home
mkdir -p ~/assistant-home/bin/0.11.0
tar -xzf assistant-0.11.0-x86_64-unknown-linux-musl.tar.gz -C ~/assistant-home/bin/0.11.0 --strip-components=1
ln -s 0.11.0 ~/assistant-home/bin/current
```

The archive holds two programs, `assistant` and `assistant-n1-worker`. Keep them together. The `bin/current` link points to the version in use: an update changes it, and your commands stay the same.

## 4. Prepare the service

```sh
~/assistant-home/bin/current/assistant --home ~/assistant-home install-service
```

The command writes a `systemd` service and a settings file, and starts nothing. It then prints a list of steps. If you have set `XDG_CONFIG_HOME`, replace `~/.config` with its value in this whole guide. Those that start with `systemd-creds` are optional: they encrypt the keys for `systemd`.

## 5. Create the server token

The assistant refuses to start without a token, a long random string of characters. It is for scripts that read the assistant’s state. You will never have to type it in the browser.

```sh
printf 'ASSISTANT_TOKEN=%s\n' "$(openssl rand -hex 32)" >> ~/.config/withnav-assistant/env
```

Only you can read this file.

## 6. Create the secrets vault

The vault encrypts the secrets you give to the assistant, such as the token of your Telegram bot.

```sh
~/assistant-home/bin/current/assistant --home ~/assistant-home vault init
```

The command ends with `state: unlocked`. The vault key is in `~/.config/withnav-assistant/vault.key`. **Copy this file to a safe place**: no backup contains it.

## 7. Start

```sh
systemctl --user daemon-reload
systemctl --user enable --now withnav-assistant
loginctl enable-linger $USER
```

The last command keeps the assistant active when you log out.

## 8. Check

```sh
journalctl --user -u withnav-assistant -n 20
```

You must see:

```text
assistant listening on http://127.0.0.1:8711
pair a browser: assistant pair --url http://127.0.0.1:8711
```

Do not copy the second line: it lacks `--home`. The right command is on the next page, [Open the assistant in a browser](devices.md).

## Try it without installing a service

Do steps 1 to 3, then start the assistant in a terminal:

```sh
ASSISTANT_TOKEN=$(openssl rand -hex 32) ~/assistant-home/bin/current/assistant --home ~/assistant-home serve
```

Leave this terminal open. `Ctrl-C` stops the assistant, and every planned start with it. In this mode, the page does not offer updates either.
