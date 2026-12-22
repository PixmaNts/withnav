# Mettre l’assistant derrière un proxy HTTPS

Un proxy HTTPS reçoit les navigateurs sur une adresse comme `https://assistant.example.com` et transmet à l’assistant. L’assistant reste sur `127.0.0.1` : personne ne le joint sans passer par le proxy.

L’assistant doit savoir deux choses :

- son **adresse publique**, celle que vous tapez dans le navigateur. Il n’accepte de changement que depuis elle ;
- l’adresse de son **proxy de confiance**. Il croit ce que ce proxy lui dit du navigateur, et personne d’autre.

Le proxy ne remplace pas la connexion : un navigateur doit toujours passer par [un lien](devices.md), par [le mot de passe](sign-in.md) ou par [votre fournisseur d’identité](sign-in.md#se-connecter-avec-authelia-ou-un-autre-fournisseur). Même ainsi, un proxy ouvert à Internet expose cet écran à tout le monde. Un réseau privé reste plus sûr.

## Configurer le proxy

Remplacez `assistant.example.com` par votre nom, qui doit déjà mener à la machine du proxy. Ces exemples supposent que le proxy et l’assistant sont sur la même machine.

### Caddy

Caddy obtient le certificat lui-même.

```text
assistant.example.com {
    reverse_proxy 127.0.0.1:8711
}
```

### Nginx

Donnez les chemins de votre certificat.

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

Sans `client_max_body_size`, Nginx refuse les fichiers de plus de 1 Mo que vous joignez à une conversation.

### Traefik

Dans un fichier lu par le fournisseur `file`. `websecure` est votre entrée HTTPS et `letsencrypt` votre résolveur de certificats : reprenez vos propres noms.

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

### Un autre proxy

Il doit envoyer trois en-têtes à l’assistant :

- `Host`, celui que le navigateur a demandé. Sans lui, ni le mot de passe ni le fournisseur d’identité ne sont proposés ;
- `X-Forwarded-For`, l’adresse du navigateur, seule ou ajoutée à la fin de la liste reçue ;
- `X-Forwarded-Proto`, `https` quand le navigateur est venu en HTTPS. Il doit remplacer la valeur envoyée par le navigateur. Sans lui, ni le mot de passe ni le fournisseur d’identité ne sont proposés.

Caddy et Traefik les envoient d’eux-mêmes. L’assistant ne lit pas l’en-tête `Forwarded`.

Le proxy ne doit pas non plus garder les réponses en mémoire, ni couper une réponse silencieuse pendant 15 secondes.

### Le proxy est ailleurs

Dans un conteneur ou sur une autre machine, le proxy ne joint pas `127.0.0.1`. Faites écouter l’assistant sur une adresse privée que le proxy atteint, avec `--listen`, et mettez cette adresse dans la configuration du proxy. Le proxy de confiance est alors l’adresse d’où il se connecte : celle de l’autre machine, ou la plage du réseau de conteneurs, par exemple `172.18.0.0/16`.

## Donner l’adresse à l’assistant

1. Sur la machine de l’assistant, écrivez l’adresse publique et le proxy dans le service :

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home install-service --public-origin https://assistant.example.com --trusted-proxy 127.0.0.1 --force
   systemctl --user daemon-reload
   systemctl --user restart withnav-assistant
   ```

2. Appairez votre navigateur à la nouvelle adresse :

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair --url https://assistant.example.com
   ```

3. Vérifiez ce que l’assistant utilise :

   ```sh
   journalctl --user -u withnav-assistant -n 20
   ```

   Vous devez lire `public address: https://assistant.example.com` et `trusted proxies: 127.0.0.1`.

Une mise à jour garde ces options et l’adresse d’écoute, et `install-service --force` aussi.

### Depuis la page

« Administration », « Réglages », « Adresse publique » règle la même chose, au prochain démarrage. Ce qui est écrit dans le service l’emporte sur la page. Pour que la page décide à nouveau :

```sh
~/assistant-home/bin/current/assistant --home ~/assistant-home install-service --from-settings --force
systemctl --user daemon-reload
systemctl --user restart withnav-assistant
```

## Ce qui change

- L’ancienne adresse, par exemple `http://127.0.0.1:8711`, n’accepte plus de changement.
- « Appareils » montre l’adresse d’où chaque navigateur a été ouvert et la dernière d’où il a été vu. L’assistant garde ces deux adresses tant que l’appareil est connecté ; elles sont donc aussi dans les sauvegardes.
- L’assistant ne reçoit plus les [appels webhook](triggers.md#un-programme-de-la-machine).

## Si ça ne marche pas

**« Cette adresse n’est pas acceptée ».** L’adresse publique n’est pas celle du navigateur. Comparez-les : `https`, le nom et le port doivent être les mêmes. Le message donne l’adresse reçue.

**Vous n’arrivez plus à ouvrir la page.** Revenez à l’adresse de la machine, puis corrigez le réglage :

```sh
~/assistant-home/bin/current/assistant --home ~/assistant-home install-service --listen 127.0.0.1:8711 --public-origin http://127.0.0.1:8711 --force
systemctl --user daemon-reload
systemctl --user restart withnav-assistant
~/assistant-home/bin/current/assistant --home ~/assistant-home pair
```

**La page ne propose ni le mot de passe ni le fournisseur d’identité.** Le proxy n’envoie pas `Host` ou `X-Forwarded-Proto`, ou la page est ouverte en `http`. Voyez [ce qu’il doit envoyer](#un-autre-proxy).

**« warning: a public address is set without a trusted proxy ».** Tous les navigateurs comptent comme un seul dans la limite de demandes. Ajoutez `--trusted-proxy`.

**Les réponses arrivent d’un seul coup.** Un proxy garde la réponse jusqu’à la fin. Vérifiez que votre configuration n’ignore pas `X-Accel-Buffering` et ne met pas les réponses en mémoire.

**`install-service` répond « cannot be kept for certain ».** Le fichier du service a été modifié à la main d’une façon que la commande ne sait pas lire. Elle n’a rien changé et affiche la ligne : relancez-la avec les options demandées.

**Vous revenez à une version plus ancienne.** La 0.11 ne connaît pas ces réglages et ne démarrerait pas. Videz-les d’abord dans la page, puis lancez `install-service --from-settings --force`.

Suite : [connecter un modèle](first-start.md).
