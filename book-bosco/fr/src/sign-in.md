# Accès, mot de passe, proxy

Ouvrir Bosco depuis un téléphone, avec un mot de passe ou à une adresse en `https`. Le premier navigateur s’ouvre avec [un lien](first-start.md#1-ouvrir-la-page).

| Vous voulez | Partie |
|---|---|
| Ouvrir Bosco sur votre téléphone | [Un téléphone](#un-téléphone) |
| Retirer un appareil perdu | [Déconnecter un appareil](#déconnecter-un-appareil) |
| Entrer sans redemander un lien | [Mot de passe](#activer-un-mot-de-passe), [Authelia ou autre](#se-connecter-avec-authelia-ou-un-autre-fournisseur) |
| Une adresse comme `https://bosco.example.com` | [Proxy HTTPS](#mettre-bosco-derrière-un-proxy-https) |

## Un téléphone

Le téléphone doit joindre la machine par un réseau privé, par exemple Tailscale. Dans les commandes, remplacez `100.64.0.10` par l’adresse de votre machine sur ce réseau.

1. Faites écouter Bosco sur cette adresse :

   ```sh
   ~/bosco-home/bin/current/bosco --home ~/bosco-home install-service --listen 100.64.0.10:8711 --force
   systemctl --user daemon-reload
   systemctl --user restart bosco
   ```

2. Appairez à nouveau votre ordinateur, avec la nouvelle adresse :

   ```sh
   ~/bosco-home/bin/current/bosco --home ~/bosco-home pair --url http://100.64.0.10:8711
   ```

3. Dans la page, ouvrez « Administration », puis « Appareils ».
4. Cliquez sur « Ajouter un appareil ». Un QR code s’affiche.
5. Scannez-le avec le téléphone, dans les cinq minutes.

Écrivez l’adresse exacte, pas `0.0.0.0` : la page refuserait vos actions. N’ouvrez jamais ce port sur Internet. À cette adresse, Bosco ne reçoit plus les [appels webhook](workflows.md#un-programme-de-la-machine).

À partir de là, ajoutez `--url http://100.64.0.10:8711` à toutes les commandes `pair` de ce guide, sauf `pair --revoke-all`.

## Déconnecter un appareil

1. Ouvrez « Administration », puis « Appareils ».
2. En face de l’appareil, cliquez sur « Déconnecter », puis sur « Oui, déconnecter ».

« Déconnecter tous les autres » ne garde que celui que vous utilisez. Si vous n’avez plus aucun navigateur connecté, faites-le depuis le terminal :

```sh
~/bosco-home/bin/current/bosco --home ~/bosco-home pair --revoke-all
```

## Activer un mot de passe

C’est facultatif. Les liens marchent toujours.

1. Dans un navigateur déjà connecté, ouvrez « Administration », puis « Connexion ».
2. Saisissez votre e-mail et un mot de passe d’au moins 12 caractères. Une phrase convient, espaces compris.
3. Cliquez sur « Activer ».

Les autres navigateurs verront l’écran « Se connecter ». L’e-mail sert seulement d’identifiant : Bosco n’y envoie rien.

Si vous lisez « Impossible à cette adresse », la page dit pourquoi :

- Elle est ouverte en `http` simple, à une adresse publique ou sous un nom de domaine : le mot de passe y circulerait en clair. Passez par un [proxy HTTPS](#mettre-bosco-derrière-un-proxy-https), ou par une adresse privée ou Tailscale.
- Elle n’est pas ouverte à l’adresse déclarée de Bosco. Ouvrez-la à cette adresse. Un proxy doit envoyer les en-têtes `Host` et `X-Forwarded-Proto`, comme [dans le guide](#un-autre-proxy).

### Se connecter

1. Ouvrez l’adresse de Bosco.
2. Saisissez l’e-mail et le mot de passe, puis cliquez sur « Se connecter ».

Le navigateur reste connecté 30 jours. Il apparaît dans « Appareils », où vous pouvez le déconnecter comme les autres.

Après une erreur, l’essai suivant prend un peu plus de temps, jusqu’à quatre secondes. Le compte n’est jamais bloqué.

### Changer le mot de passe

1. Ouvrez « Administration », puis « Connexion ».
2. Saisissez le mot de passe actuel, puis le nouveau.
3. Cliquez sur « Changer le mot de passe ».

Les autres navigateurs sont déconnectés et les liens en attente annulés.

### Mot de passe oublié

Bosco n’envoie pas de message de secours. Il faut un accès à sa machine.

1. Sur la machine de Bosco, demandez un lien :

   ```sh
   ~/bosco-home/bin/current/bosco --home ~/bosco-home pair
   ```

   Si Bosco écoute à une autre adresse, ajoutez-la avec `--url`, comme pour [un téléphone](#un-téléphone).

2. Ouvrez ce lien dans votre navigateur.
3. Dans les dix minutes, ouvrez « Administration », puis « Connexion », et choisissez un nouveau mot de passe. L’ancien n’est pas demandé, une seule fois.

Les dix minutes sont passées ? Demandez un autre lien. Il faut un lien du terminal. Après un lien créé dans « Appareils », l’ancien mot de passe est demandé.

### Désactiver le mot de passe

1. Ouvrez « Administration », puis « Connexion ».
2. Cliquez sur « Désactiver ».
3. Saisissez le mot de passe actuel s’il est demandé, puis cliquez sur « Oui, désactiver ».

L’e-mail et le mot de passe sont effacés. Les navigateurs connectés le restent ; pour en ajouter un, il faut de nouveau un lien, ou votre fournisseur d’identité s’il est activé.

## Se connecter avec Authelia ou un autre fournisseur

C’est facultatif aussi, avec ou sans mot de passe. Vous entrez avec le compte que vous avez déjà chez un fournisseur OpenID Connect : Authelia, Authentik, Keycloak… Une seule identité peut entrer, la vôtre, que vous liez une fois. Les liens marchent toujours.

Il faut que Bosco soit ouvert à une adresse où un mot de passe serait accepté, et que le fournisseur soit en `https`.

### Déclarer Bosco dans Authelia

1. Dans Bosco, ouvrez « Administration », puis « Connexion ». Copiez l’« Adresse de retour à déclarer chez le fournisseur ».
2. Fabriquez un secret. Gardez le « Random Password » pour Bosco, et le « Digest » pour Authelia :

   ```sh
   authelia crypto hash generate pbkdf2 --variant sha512 --random --random.length 72 --random.charset rfc3986
   ```

3. Dans la configuration d’Authelia, ajoutez ce client, avec votre « Digest » et votre adresse de retour :

   ```yaml
   identity_providers:
     oidc:
       clients:
         - client_id: 'bosco'
           client_name: 'Bosco'
           client_secret: '$pbkdf2-sha512$310000$…'
           authorization_policy: 'one_factor'
           require_pkce: true
           pkce_challenge_method: 'S256'
           redirect_uris:
             - 'https://bosco.exemple.fr/api/v1/sign-in/oidc/callback'
           scopes:
             - 'openid'
           token_endpoint_auth_method: 'client_secret_basic'
   ```

4. Redémarrez Authelia.

Mettez `authorization_policy: 'two_factor'` si vos comptes Authelia ont un second facteur. Authelia redemande votre accord à chaque connexion ; `pre_configured_consent_duration: '1 month'` lui permet de le retenir.

Si Authelia n’a encore aucun client, il lui faut d’abord une clé et un `hmac_secret` : voyez [sa documentation](https://www.authelia.com/configuration/identity-providers/openid-connect/provider/).

### Le régler dans Bosco

1. Dans « Connexion », saisissez l’adresse d’Authelia, par exemple `https://auth.exemple.fr`, sans barre à la fin. Cliquez sur « Vérifier ».
2. Saisissez l’identifiant du client, `bosco`, et le « Random Password ». Il va dans le [coffre des secrets](install.md#6-créer-le-coffre-des-secrets) et n’est plus jamais affiché. Collez-le seul, sans espace : si votre terminal l’a affiché suivi d’un `%`, ce signe n’en fait pas partie.
3. Donnez un nom pour le bouton, par exemple « Authelia », puis cliquez sur « Enregistrer ».
4. Cliquez sur « Lier mon identité ». Connectez-vous chez Authelia et acceptez.

De retour dans Bosco, vous lisez « Identité liée ». L’écran de connexion propose maintenant « Se connecter avec Authelia ». Une autre personne qui a un compte chez Authelia n’entre pas.

Si un mot de passe est activé, il est demandé pour lier, pour changer un fournisseur déjà lié et pour désactiver.

### Avec un autre fournisseur

Créez-y un client « confidentiel » (ou « web »), avec ces réglages :

| Réglage | Valeur |
|---|---|
| Type de flux | code d’autorisation (`authorization_code`) |
| PKCE | `S256` |
| Adresse de retour | celle que montre « Connexion », à la lettre près |
| Portée (scope) | `openid` |
| Authentification du client | `client_secret_basic`, ou `client_secret_post` |

L’adresse du fournisseur est celle qu’il appelle « issuer ». Elle a souvent un chemin, comme `https://auth.exemple.fr/realms/maison` pour Keycloak, et parfois une barre à la fin.

### Si cela ne marche pas

| Vous lisez | Que faire |
|---|---|
| « Le fournisseur ne répond pas » | Entrez avec un lien ou le mot de passe. Vérifiez que la machine de Bosco joint cette adresse. S’il vient de s’arrêter, vous pouvez voir la page d’erreur du navigateur à la place. |
| « ne reconnaît pas le certificat » | Ajoutez votre autorité de certification à celles du système de cette machine. |
| « se présente sous une autre adresse » | Recopiez l’adresse donnée dans le détail, barre finale comprise. |
| « ne reconnaît pas Bosco » | L’identifiant ou le secret diffère. Bosco prend le secret en clair, Authelia son empreinte. Vérifiez aussi qu’aucun `%` n’a été copié à la fin : zsh en affiche un après un texte sans retour à la ligne. Collez de nouveau le secret, enregistrez, puis recommencez. |
| « Cette identité n’est pas celle liée » | Déconnectez-vous chez le fournisseur, puis recommencez avec votre compte. |
| « En panne » dans « Connexion » | Le secret ne peut pas être lu dans le coffre : la page dit pourquoi. |

Une erreur affichée par Authelia sur l’adresse de retour (`redirect_uri`) veut dire que celle de sa configuration n’est pas exactement celle que montre « Connexion ».

Pour le désactiver, cliquez sur « Désactiver » dans la même partie de la page. Les réglages, l’identité liée et le secret sont effacés ; les navigateurs connectés le restent.

Si le coffre des secrets est verrouillé à ce moment, cette façon d’entrer se ferme quand même. Le secret, lui, reste chiffré dans le coffre : il ne sert plus, et le prochain fournisseur que vous réglerez le remplacera.

## Mettre Bosco derrière un proxy HTTPS

Un proxy HTTPS reçoit les navigateurs sur une adresse comme `https://bosco.example.com` et transmet à Bosco. Bosco reste sur `127.0.0.1` : personne ne le joint sans passer par le proxy.

Bosco doit savoir deux choses :

- son **adresse publique**, celle que vous tapez dans le navigateur. Il n’accepte de changement que depuis elle ;
- l’adresse de son **proxy de confiance**. Il croit ce que ce proxy lui dit du navigateur, et personne d’autre.

Le proxy ne remplace pas la connexion : un navigateur doit toujours passer par [un lien](first-start.md#1-ouvrir-la-page), par [le mot de passe](#activer-un-mot-de-passe) ou par [votre fournisseur d’identité](#se-connecter-avec-authelia-ou-un-autre-fournisseur). Même ainsi, un proxy ouvert à Internet expose cet écran à tout le monde. Un réseau privé reste plus sûr.

### Configurer le proxy

Remplacez `bosco.example.com` par votre nom, qui doit déjà mener à la machine du proxy. Ces exemples supposent que le proxy et Bosco sont sur la même machine.

#### Caddy

Caddy obtient le certificat lui-même.

```text
bosco.example.com {
    reverse_proxy 127.0.0.1:8711
}
```

#### Nginx

Donnez les chemins de votre certificat.

```nginx
server {
    listen 443 ssl;
    server_name bosco.example.com;

    ssl_certificate     /etc/letsencrypt/live/bosco.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/bosco.example.com/privkey.pem;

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

#### Traefik

Dans un fichier lu par le fournisseur `file`. `websecure` est votre entrée HTTPS et `letsencrypt` votre résolveur de certificats : reprenez vos propres noms.

```yaml
http:
  routers:
    bosco:
      rule: "Host(`bosco.example.com`)"
      entryPoints: [websecure]
      service: bosco
      tls:
        certResolver: letsencrypt
  services:
    bosco:
      loadBalancer:
        servers:
          - url: "http://127.0.0.1:8711"
```

#### Un autre proxy

Il doit envoyer trois en-têtes à Bosco :

- `Host`, celui que le navigateur a demandé. Sans lui, ni le mot de passe ni le fournisseur d’identité ne sont proposés ;
- `X-Forwarded-For`, l’adresse du navigateur, seule ou ajoutée à la fin de la liste reçue ;
- `X-Forwarded-Proto`, `https` quand le navigateur est venu en HTTPS. Il doit remplacer la valeur envoyée par le navigateur. Sans lui, ni le mot de passe ni le fournisseur d’identité ne sont proposés.

Caddy et Traefik les envoient d’eux-mêmes. Bosco ne lit pas l’en-tête `Forwarded`.

Le proxy ne doit pas non plus garder les réponses en mémoire, ni couper une réponse silencieuse pendant 15 secondes.

#### Le proxy est ailleurs

Dans un conteneur ou sur une autre machine, le proxy ne joint pas `127.0.0.1`. Faites écouter Bosco sur une adresse privée que le proxy atteint, avec `--listen`, et mettez cette adresse dans la configuration du proxy. Le proxy de confiance est alors l’adresse d’où il se connecte : celle de l’autre machine, ou la plage du réseau de conteneurs, par exemple `172.18.0.0/16`.

### Donner l’adresse à Bosco

1. Sur la machine de Bosco, écrivez l’adresse publique et le proxy dans le service :

   ```sh
   ~/bosco-home/bin/current/bosco --home ~/bosco-home install-service --public-origin https://bosco.example.com --trusted-proxy 127.0.0.1 --force
   systemctl --user daemon-reload
   systemctl --user restart bosco
   ```

2. Appairez votre navigateur à la nouvelle adresse :

   ```sh
   ~/bosco-home/bin/current/bosco --home ~/bosco-home pair --url https://bosco.example.com
   ```

3. Vérifiez ce que Bosco utilise :

   ```sh
   journalctl --user -u bosco -n 20
   ```

   Vous devez lire `public address: https://bosco.example.com` et `trusted proxies: 127.0.0.1`.

Une mise à jour garde ces options et l’adresse d’écoute, et `install-service --force` aussi.

#### Depuis la page

« Administration », « Réglages », « Adresse publique » règle la même chose. La page propose alors « Redémarrer Bosco ». Ce qui est écrit dans le service l’emporte sur la page. Pour que la page décide à nouveau :

```sh
~/bosco-home/bin/current/bosco --home ~/bosco-home install-service --from-settings --force
systemctl --user daemon-reload
systemctl --user restart bosco
```

### Ce qui change

- L’ancienne adresse, par exemple `http://127.0.0.1:8711`, n’accepte plus de changement.
- « Appareils » montre l’adresse d’où chaque navigateur a été ouvert et la dernière d’où il a été vu. Bosco garde ces deux adresses tant que l’appareil est connecté ; elles sont donc aussi dans les sauvegardes.
- Bosco ne reçoit plus les [appels webhook](workflows.md#un-programme-de-la-machine).

### Si ça ne marche pas

**« Cette adresse n’est pas acceptée ».** L’adresse publique n’est pas celle du navigateur. Comparez-les : `https`, le nom et le port doivent être les mêmes. Le message donne l’adresse reçue.

**Vous n’arrivez plus à ouvrir la page.** Revenez à l’adresse de la machine, puis corrigez le réglage :

```sh
~/bosco-home/bin/current/bosco --home ~/bosco-home install-service --listen 127.0.0.1:8711 --public-origin http://127.0.0.1:8711 --force
systemctl --user daemon-reload
systemctl --user restart bosco
~/bosco-home/bin/current/bosco --home ~/bosco-home pair
```

**La page ne propose ni le mot de passe ni le fournisseur d’identité.** Le proxy n’envoie pas `Host` ou `X-Forwarded-Proto`, ou la page est ouverte en `http`. Voyez [ce qu’il doit envoyer](#un-autre-proxy).

**« warning: a public address is set without a trusted proxy ».** Tous les navigateurs comptent comme un seul dans la limite de demandes. Ajoutez `--trusted-proxy`.

**Les réponses arrivent d’un seul coup.** Un proxy garde la réponse jusqu’à la fin. Vérifiez que votre configuration n’ignore pas `X-Accel-Buffering` et ne met pas les réponses en mémoire.

**`install-service` répond « is left as it is ».** Le fichier du service contient des lignes ajoutées ou modifiées à la main. La commande n’a rien changé et les affiche : déplacez le fichier, puis relancez-la avec les options à garder. Vos ajouts vont dans un complément (`systemctl --user edit bosco`).

## Désactiver l’authentification (dangereux)

**Quiconque atteint l’adresse de Bosco le contrôle alors entièrement.** Sans lien ni mot de passe, il peut lire vos conversations et vos fichiers, utiliser les outils et les clés que vous avez confiés à Bosco, créer des workflows et changer tous les réglages.

Un seul cas est raisonnable : quelque chose, devant Bosco, contrôle déjà les accès. Par exemple un proxy qui a sa propre connexion, ou un réseau privé dont vous êtes la seule personne. Ne le faites jamais à une adresse ouverte sur Internet.

### La désactiver

La page de Bosco n’a pas ce réglage : il faut un accès à sa machine.

1. Ouvrez le fichier `~/bosco-home/config/bosco.json`. Créez-le s’il n’existe pas.
2. Ajoutez-y cette ligne, en gardant les autres :

   ```json
   {
     "authentication": "off-anyone-can-take-control"
   }
   ```

3. Redémarrez Bosco :

   ```sh
   systemctl --user restart bosco
   ```

Toute autre valeur empêche Bosco de démarrer. Pour un seul lancement à la main, ajoutez plutôt `--dangerously-disable-authentication` à la commande `serve`.

Un avertissement apparaît à chaque démarrage dans le journal, dans la commande `health`, et en haut de chaque écran. Il ne peut pas être masqué.

### Ce qui vous protège encore

- Un autre site web ne peut pas agir à travers votre navigateur : Bosco refuse les demandes qui viennent d’ailleurs.
- Bosco ne répond qu’à ses propres adresses : celle de `--listen`, et celle de `--public-origin` s’il y en a une. Un site ne peut donc pas faire pointer son nom vers lui pour vous lire. Si vous lisez une erreur `403` avec le code `host`, ouvrez l’une de ces adresses.

Cela n’arrête que les sites web. Un programme, sur votre machine ou sur votre réseau, choisit l’adresse qu’il annonce : rien ne l’arrête. Avec `--listen 0.0.0.0`, chaque machine qui atteint la vôtre peut donc prendre le contrôle, même si un navigateur y lit une erreur `403`.

### La rétablir

1. Retirez la ligne `authentication` du fichier. Ne passez plus `--dangerously-disable-authentication`.
2. Redémarrez Bosco, comme ci-dessus.

Les appareils connectés, l’e-mail, le mot de passe et le fournisseur d’identité n’ont pas changé : ils servent de nouveau. Pour déconnecter tous les appareils avant cela, lancez `~/bosco-home/bin/current/bosco --home ~/bosco-home pair --revoke-all`. Retirez aussi cette ligne avant de revenir à une version plus ancienne, qui refuserait le fichier.

Suite : [sauvegarder, restaurer, mettre à jour](backup-update.md).
