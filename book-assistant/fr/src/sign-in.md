# Se connecter avec un mot de passe

C’est facultatif. Sans mot de passe, chaque nouveau navigateur demande [un lien](devices.md). Avec un mot de passe, votre e-mail et lui suffisent. Les liens marchent toujours.

## L’activer

1. Dans un navigateur déjà connecté, ouvrez « Administration », puis « Connexion ».
2. Saisissez votre e-mail et un mot de passe d’au moins 12 caractères. Une phrase convient, espaces compris.
3. Cliquez sur « Activer ».

Les autres navigateurs verront l’écran « Se connecter ». L’e-mail sert seulement d’identifiant : l’assistant n’y envoie rien.

Si vous lisez « Impossible à cette adresse », la page dit pourquoi :

- Elle est ouverte en `http` simple, à une adresse publique ou sous un nom de domaine : le mot de passe y circulerait en clair. Passez par un [proxy HTTPS](behind-a-proxy.md), ou par une adresse privée ou Tailscale.
- Elle n’est pas ouverte à l’adresse déclarée de l’assistant. Ouvrez-la à cette adresse. Un proxy doit envoyer les en-têtes `Host` et `X-Forwarded-Proto`, comme [dans le guide](behind-a-proxy.md#un-autre-proxy).

## Se connecter

1. Ouvrez l’adresse de l’assistant.
2. Saisissez l’e-mail et le mot de passe, puis cliquez sur « Se connecter ».

Le navigateur reste connecté 30 jours. Il apparaît dans « Appareils », où vous pouvez le déconnecter comme les autres.

Après une erreur, l’essai suivant prend un peu plus de temps, jusqu’à quatre secondes. Le compte n’est jamais bloqué.

## Changer le mot de passe

1. Ouvrez « Administration », puis « Connexion ».
2. Saisissez le mot de passe actuel, puis le nouveau.
3. Cliquez sur « Changer le mot de passe ».

Les autres navigateurs sont déconnectés et les liens en attente annulés.

## Mot de passe oublié

L’assistant n’envoie pas de message de secours. Il faut un accès à sa machine.

1. Sur la machine de l’assistant, demandez un lien :

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair
   ```

   Si l’assistant écoute à une autre adresse, ajoutez-la avec `--url`, comme pour [un téléphone](devices.md#un-téléphone).

2. Ouvrez ce lien dans votre navigateur.
3. Dans les dix minutes, ouvrez « Administration », puis « Connexion », et choisissez un nouveau mot de passe. L’ancien n’est pas demandé, une seule fois.

Les dix minutes sont passées ? Demandez un autre lien. Il faut un lien du terminal. Après un lien créé dans « Appareils », l’ancien mot de passe est demandé.

## Le désactiver

1. Ouvrez « Administration », puis « Connexion ».
2. Cliquez sur « Désactiver ».
3. Saisissez le mot de passe actuel s’il est demandé, puis cliquez sur « Oui, désactiver ».

L’e-mail et le mot de passe sont effacés. Les navigateurs connectés le restent ; pour en ajouter un, il faut de nouveau un lien.

Suite : [connecter un modèle](first-start.md).
