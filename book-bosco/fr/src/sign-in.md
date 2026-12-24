# Se connecter avec un mot de passe

C’est facultatif. Sans mot de passe, chaque nouveau navigateur demande [un lien](devices.md). Avec un mot de passe, votre e-mail et lui suffisent. Les liens marchent toujours.

## L’activer

1. Dans un navigateur déjà connecté, ouvrez « Administration », puis « Connexion ».
2. Saisissez votre e-mail et un mot de passe d’au moins 12 caractères. Une phrase convient, espaces compris.
3. Cliquez sur « Activer ».

Les autres navigateurs verront l’écran « Se connecter ». L’e-mail sert seulement d’identifiant : Bosco n’y envoie rien.

Si vous lisez « Impossible à cette adresse », la page dit pourquoi :

- Elle est ouverte en `http` simple, à une adresse publique ou sous un nom de domaine : le mot de passe y circulerait en clair. Passez par un [proxy HTTPS](behind-a-proxy.md), ou par une adresse privée ou Tailscale.
- Elle n’est pas ouverte à l’adresse déclarée de Bosco. Ouvrez-la à cette adresse. Un proxy doit envoyer les en-têtes `Host` et `X-Forwarded-Proto`, comme [dans le guide](behind-a-proxy.md#un-autre-proxy).

## Se connecter

1. Ouvrez l’adresse de Bosco.
2. Saisissez l’e-mail et le mot de passe, puis cliquez sur « Se connecter ».

Le navigateur reste connecté 30 jours. Il apparaît dans « Appareils », où vous pouvez le déconnecter comme les autres.

Après une erreur, l’essai suivant prend un peu plus de temps, jusqu’à quatre secondes. Le compte n’est jamais bloqué.

## Changer le mot de passe

1. Ouvrez « Administration », puis « Connexion ».
2. Saisissez le mot de passe actuel, puis le nouveau.
3. Cliquez sur « Changer le mot de passe ».

Les autres navigateurs sont déconnectés et les liens en attente annulés.

## Mot de passe oublié

Bosco n’envoie pas de message de secours. Il faut un accès à sa machine.

1. Sur la machine de Bosco, demandez un lien :

   ```sh
   ~/bosco-home/bin/current/bosco --home ~/bosco-home pair
   ```

   Si Bosco écoute à une autre adresse, ajoutez-la avec `--url`, comme pour [un téléphone](devices.md#un-téléphone).

2. Ouvrez ce lien dans votre navigateur.
3. Dans les dix minutes, ouvrez « Administration », puis « Connexion », et choisissez un nouveau mot de passe. L’ancien n’est pas demandé, une seule fois.

Les dix minutes sont passées ? Demandez un autre lien. Il faut un lien du terminal. Après un lien créé dans « Appareils », l’ancien mot de passe est demandé.

## Le désactiver

1. Ouvrez « Administration », puis « Connexion ».
2. Cliquez sur « Désactiver ».
3. Saisissez le mot de passe actuel s’il est demandé, puis cliquez sur « Oui, désactiver ».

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
2. Saisissez l’identifiant du client, `bosco`, et le « Random Password ». Il va dans le [coffre des secrets](first-start.md) et n’est plus jamais affiché. Collez-le seul, sans espace : si votre terminal l’a affiché suivi d’un `%`, ce signe n’en fait pas partie.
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
| « ne reconnaît pas Bosco » | L’identifiant ou le secret diffère. Bosco prend le secret en clair, Authelia son empreinte. Vérifiez aussi qu’aucun `%` n’a été copié à la fin : zsh en affiche un après un texte sans retour à la ligne. Collez de nouveau le secret, enregistrez, puis recommencez. |
| « Cette identité n’est pas celle liée » | Déconnectez-vous chez le fournisseur, puis recommencez avec votre compte. |
| « En panne » dans « Connexion » | Le secret ne peut pas être lu dans le coffre : la page dit pourquoi. |

Une erreur affichée par Authelia sur l’adresse de retour (`redirect_uri`) veut dire que celle de sa configuration n’est pas exactement celle que montre « Connexion ».

Pour le désactiver, cliquez sur « Désactiver » dans la même partie de la page. Les réglages, l’identité liée et le secret sont effacés ; les navigateurs connectés le restent.

Si le coffre des secrets est verrouillé à ce moment, cette façon d’entrer se ferme quand même. Le secret, lui, reste chiffré dans le coffre : il ne sert plus, et le prochain fournisseur que vous réglerez le remplacera.

## Désactiver l’authentification (dangereux)

**Quiconque atteint l’adresse de Bosco le contrôle alors entièrement.** Sans lien ni mot de passe, il peut lire vos conversations et vos fichiers, utiliser les outils et les clés que vous avez confiés à Bosco, créer des workflows et changer tous les réglages.

Un seul cas est raisonnable : quelque chose, devant Bosco, contrôle déjà les accès. Par exemple un proxy qui a sa propre connexion, ou un réseau privé dont vous êtes la seule personne. Ne le faites jamais à une adresse ouverte sur Internet.

### La désactiver

La page de Bosco n’a pas ce réglage : il faut un accès à sa machine.

1. Ouvrez le fichier `~/bosco-home/config/bosco.json`. Créez-le s’il n’existe pas.
2. Ajoutez-y cette ligne, en gardant les autres :

   ```json
   {
     "authentication": "off-anyone-can-take-control"
   }
   ```

3. Redémarrez Bosco :

   ```sh
   systemctl --user restart bosco
   ```

Toute autre valeur empêche Bosco de démarrer. Pour un seul lancement à la main, ajoutez plutôt `--dangerously-disable-authentication` à la commande `serve`.

Un avertissement apparaît à chaque démarrage dans le journal, dans la commande `health`, et en haut de chaque écran. Il ne peut pas être masqué.

### Ce qui vous protège encore

- Un autre site web ne peut pas agir à travers votre navigateur : Bosco refuse les demandes qui viennent d’ailleurs.
- Bosco ne répond qu’à ses propres adresses : celle de `--listen`, et celle de `--public-origin` s’il y en a une. Un site ne peut donc pas faire pointer son nom vers lui pour vous lire. Si vous lisez une erreur `403` avec le code `host`, ouvrez l’une de ces adresses.

Cela n’arrête que les sites web. Un programme, sur votre machine ou sur votre réseau, choisit l’adresse qu’il annonce : rien ne l’arrête. Avec `--listen 0.0.0.0`, chaque machine qui atteint la vôtre peut donc prendre le contrôle, même si un navigateur y lit une erreur `403`.

### La rétablir

1. Retirez la ligne `authentication` du fichier. Ne passez plus `--dangerously-disable-authentication`.
2. Redémarrez Bosco, comme ci-dessus.

Les appareils connectés, l’e-mail, le mot de passe et le fournisseur d’identité n’ont pas changé : ils servent de nouveau. Pour déconnecter tous les appareils avant cela, lancez `~/bosco-home/bin/current/bosco --home ~/bosco-home pair --revoke-all`. Retirez aussi cette ligne avant de revenir à une version plus ancienne, qui refuserait le fichier.

Suite : [connecter un modèle](first-start.md).
