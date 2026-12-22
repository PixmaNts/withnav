# Installer Bosco <a id="installer-lassistant"></a>

À la fin de cette page, Bosco tourne en permanence sur votre machine. Les commandes ci-dessous sont pour la version 0.12.0 sur `x86_64`. Sur `aarch64`, remplacez ce mot dans les noms de fichiers.

Tout tient dans un seul dossier, `~/bosco-home`. Toutes les commandes de ce guide le nomment avec `--home`. **N’oubliez jamais cette option** : sans elle, le programme cherche ses données ailleurs et ne les trouve pas.

Si Bosco est déjà installé en 0.11, suivez plutôt [Venir de la 0.11](from-0-11.md). Votre dossier s’appelle alors `~/assistant-home` : gardez-le, et lisez `~/assistant-home` partout où ce guide écrit `~/bosco-home`.

## 1. Télécharger l’archive

Prenez l’archive dont le nom commence par `bosco-`, et sa signature, sur la [page des versions](https://github.com/PixmaNts/withnav/releases).

```sh
cd ~
curl -LO https://github.com/PixmaNts/withnav/releases/download/v0.12.0/bosco-0.12.0-x86_64-unknown-linux-musl.tar.gz
curl -LO https://github.com/PixmaNts/withnav/releases/download/v0.12.0/bosco-0.12.0-x86_64-unknown-linux-musl.tar.gz.minisig
```

## 2. Vérifier la signature

Installez `minisign` avec le gestionnaire de paquets de votre système, puis :

```sh
minisign -Vm bosco-0.12.0-x86_64-unknown-linux-musl.tar.gz -P RWSZh+WDP4xWzggxBg2MWicj0UsxCu0Y8QCN9JvK7YMpPq2rZW6Azih1
```

Si la vérification échoue, n’installez pas cette archive.

## 3. Décompresser

```sh
mkdir -m 700 ~/bosco-home
mkdir -p ~/bosco-home/bin/0.12.0
tar -xzf bosco-0.12.0-x86_64-unknown-linux-musl.tar.gz -C ~/bosco-home/bin/0.12.0 --strip-components=1
ln -s 0.12.0 ~/bosco-home/bin/current
```

L’archive contient deux programmes, `bosco` et `bosco-n1-worker`. Gardez-les ensemble. Le lien `bin/current` désigne la version utilisée : une mise à jour le changera, vos commandes resteront les mêmes.

## 4. Préparer le service

```sh
~/bosco-home/bin/current/bosco --home ~/bosco-home install-service
```

La commande écrit un service `systemd` et un fichier de réglages, sans rien démarrer. Elle affiche ensuite une liste d’étapes en anglais. Si vous avez défini `XDG_CONFIG_HOME`, remplacez `~/.config` par sa valeur dans tout ce guide. Celles qui commencent par `systemd-creds` sont facultatives : elles servent à chiffrer les clés pour `systemd`.

## 5. Créer le jeton du serveur

Bosco refuse de démarrer sans un jeton, une longue suite de caractères tirée au hasard. Il sert aux scripts qui lisent l’état de Bosco. Vous n’aurez jamais à le taper dans le navigateur.

```sh
printf 'BOSCO_TOKEN=%s\n' "$(openssl rand -hex 32)" >> ~/.config/bosco/env
```

Ce fichier n’est lisible que par vous.

## 6. Créer le coffre des secrets

Le coffre chiffre les secrets que vous confierez à Bosco, comme le jeton de votre bot Telegram.

```sh
~/bosco-home/bin/current/bosco --home ~/bosco-home vault init
```

La commande finit par `state: unlocked`. La clé du coffre est dans `~/.config/bosco/vault.key`. **Copiez ce fichier en lieu sûr** : il n’est dans aucune sauvegarde.

## 7. Démarrer

```sh
systemctl --user daemon-reload
systemctl --user enable --now bosco
loginctl enable-linger $USER
```

La dernière commande garde Bosco actif quand vous fermez votre session.

## 8. Vérifier

```sh
journalctl --user -u bosco -n 20
```

Vous devez voir :

```text
Bosco listening on http://127.0.0.1:8711
pair a browser: bosco pair --url http://127.0.0.1:8711
```

Ne copiez pas la seconde ligne : il y manque `--home`. La bonne commande est à la page suivante, [Ouvrir Bosco dans un navigateur](devices.md).

## Essayer sans installer de service

Faites les étapes 1 à 3, puis lancez Bosco dans un terminal :

```sh
BOSCO_TOKEN=$(openssl rand -hex 32) ~/bosco-home/bin/current/bosco --home ~/bosco-home serve
```

Laissez ce terminal ouvert. `Ctrl-C` arrête Bosco, et avec lui tous les départs prévus. La page ne propose pas non plus les mises à jour dans ce mode.
