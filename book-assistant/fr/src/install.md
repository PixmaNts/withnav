# Installer l’assistant

À la fin de cette page, l’assistant tourne en permanence sur votre machine. Les commandes ci-dessous sont pour la version 0.11.0 sur `x86_64`. Sur `aarch64`, remplacez ce mot dans les noms de fichiers.

Tout tient dans un seul dossier, `~/assistant-home`. Toutes les commandes de ce guide le nomment avec `--home`. **N’oubliez jamais cette option** : sans elle, le programme cherche ses données ailleurs et ne les trouve pas.

## 1. Télécharger l’archive

Prenez l’archive dont le nom commence par `assistant-`, et sa signature, sur la [page des versions](https://github.com/PixmaNts/withnav/releases).

```sh
cd ~
curl -LO https://github.com/PixmaNts/withnav/releases/download/v0.11.0/assistant-0.11.0-x86_64-unknown-linux-musl.tar.gz
curl -LO https://github.com/PixmaNts/withnav/releases/download/v0.11.0/assistant-0.11.0-x86_64-unknown-linux-musl.tar.gz.minisig
```

## 2. Vérifier la signature

Installez `minisign` avec le gestionnaire de paquets de votre système, puis :

```sh
minisign -Vm assistant-0.11.0-x86_64-unknown-linux-musl.tar.gz -P RWSZh+WDP4xWzggxBg2MWicj0UsxCu0Y8QCN9JvK7YMpPq2rZW6Azih1
```

Si la vérification échoue, n’installez pas cette archive.

## 3. Décompresser

```sh
mkdir -m 700 ~/assistant-home
mkdir -p ~/assistant-home/bin/0.11.0
tar -xzf assistant-0.11.0-x86_64-unknown-linux-musl.tar.gz -C ~/assistant-home/bin/0.11.0 --strip-components=1
ln -s 0.11.0 ~/assistant-home/bin/current
```

L’archive contient deux programmes, `assistant` et `assistant-n1-worker`. Gardez-les ensemble. Le lien `bin/current` désigne la version utilisée : une mise à jour le changera, vos commandes resteront les mêmes.

## 4. Préparer le service

```sh
~/assistant-home/bin/current/assistant --home ~/assistant-home install-service
```

La commande écrit un service `systemd` et un fichier de réglages, sans rien démarrer. Elle affiche ensuite une liste d’étapes en anglais. Si vous avez défini `XDG_CONFIG_HOME`, remplacez `~/.config` par sa valeur dans tout ce guide. Celles qui commencent par `systemd-creds` sont facultatives : elles servent à chiffrer les clés pour `systemd`.

## 5. Créer le jeton du serveur

L’assistant refuse de démarrer sans un jeton, une longue suite de caractères tirée au hasard. Il sert aux scripts qui lisent l’état de l’assistant. Vous n’aurez jamais à le taper dans le navigateur.

```sh
printf 'ASSISTANT_TOKEN=%s\n' "$(openssl rand -hex 32)" >> ~/.config/withnav-assistant/env
```

Ce fichier n’est lisible que par vous.

## 6. Créer le coffre des secrets

Le coffre chiffre les secrets que vous confierez à l’assistant, comme le jeton de votre bot Telegram.

```sh
~/assistant-home/bin/current/assistant --home ~/assistant-home vault init
```

La commande finit par `state: unlocked`. La clé du coffre est dans `~/.config/withnav-assistant/vault.key`. **Copiez ce fichier en lieu sûr** : il n’est dans aucune sauvegarde.

## 7. Démarrer

```sh
systemctl --user daemon-reload
systemctl --user enable --now withnav-assistant
loginctl enable-linger $USER
```

La dernière commande garde l’assistant actif quand vous fermez votre session.

## 8. Vérifier

```sh
journalctl --user -u withnav-assistant -n 20
```

Vous devez voir :

```text
assistant listening on http://127.0.0.1:8711
pair a browser: assistant pair --url http://127.0.0.1:8711
```

Ne copiez pas la seconde ligne : il y manque `--home`. La bonne commande est à la page suivante, [Ouvrir l’assistant dans un navigateur](devices.md).

## Essayer sans installer de service

Faites les étapes 1 à 3, puis lancez l’assistant dans un terminal :

```sh
ASSISTANT_TOKEN=$(openssl rand -hex 32) ~/assistant-home/bin/current/assistant --home ~/assistant-home serve
```

Laissez ce terminal ouvert. `Ctrl-C` arrête l’assistant, et avec lui tous les départs prévus. La page ne propose pas non plus les mises à jour dans ce mode.
