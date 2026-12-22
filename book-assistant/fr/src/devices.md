# Ouvrir l’assistant dans un navigateur

Un navigateur doit être **appairé**, c’est-à-dire reconnu par l’assistant, avant de l’ouvrir. L’assistant n’a pas de mot de passe : il donne un lien qui ne sert qu’une fois.

## Le premier navigateur

1. Sur la machine de l’assistant, demandez un lien :

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair
   ```

2. Copiez l’adresse affichée après `open`. Elle ressemble à `http://127.0.0.1:8711/#pair=…`.
3. Ouvrez-la dans votre navigateur, dans les cinq minutes.

L’écran du premier lancement s’affiche. Le navigateur reste connecté 30 jours.

Si vous lisez « Appairage refusé », le lien a expiré ou a déjà servi. Refaites l’étape 1. L’écran « Appairer ce navigateur » montre une commande sans `--home` : gardez celle de ce guide.

## L’assistant est sur un serveur

L’adresse `127.0.0.1` ne marche que sur la machine elle-même. Depuis votre ordinateur, le plus simple est un tunnel SSH :

```sh
ssh -L 8711:127.0.0.1:8711 vous@votre-serveur
```

Laissez-le ouvert, puis ouvrez le lien d’appairage sur votre ordinateur, sans rien y changer.

## Un téléphone

Le téléphone doit joindre la machine par un réseau privé, par exemple Tailscale. Dans les commandes, remplacez `100.64.0.10` par l’adresse de votre machine sur ce réseau.

1. Faites écouter l’assistant sur cette adresse :

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home install-service --listen 100.64.0.10:8711 --force
   systemctl --user daemon-reload
   systemctl --user restart withnav-assistant
   ```

2. Appairez à nouveau votre ordinateur, avec la nouvelle adresse :

   ```sh
   ~/assistant-home/bin/current/assistant --home ~/assistant-home pair --url http://100.64.0.10:8711
   ```

3. Dans la page, ouvrez « Administration », puis « Appareils ».
4. Cliquez sur « Ajouter un appareil ». Un QR code s’affiche.
5. Scannez-le avec le téléphone, dans les cinq minutes.

Écrivez l’adresse exacte, pas `0.0.0.0` : la page refuserait vos actions. N’ouvrez jamais ce port sur Internet. À cette adresse, l’assistant ne reçoit plus les [appels webhook](triggers.md#un-programme-de-la-machine).

À partir de là, ajoutez `--url http://100.64.0.10:8711` à toutes les commandes `pair` de ce guide, sauf `pair --revoke-all`.

### Derrière un proxy HTTPS

Si vous avez déjà un proxy HTTPS de confiance, laissez l’assistant sur `127.0.0.1`.

1. Ouvrez le service avec `systemctl --user edit --full withnav-assistant`.
2. À la fin de la ligne `ExecStart`, ajoutez `--public-origin https://assistant.exemple.fr`, avec votre adresse.
3. Redémarrez avec `systemctl --user restart withnav-assistant`.
4. Donnez cette même adresse à `pair`, avec `--url`.

Avec cette option, l’assistant ne reçoit plus les [appels webhook](triggers.md#un-programme-de-la-machine).

## Déconnecter un appareil

1. Ouvrez « Administration », puis « Appareils ».
2. En face de l’appareil, cliquez sur « Déconnecter », puis sur « Oui, déconnecter ».

« Déconnecter tous les autres » ne garde que celui que vous utilisez. Si vous n’avez plus aucun navigateur connecté, faites-le depuis le terminal :

```sh
~/assistant-home/bin/current/assistant --home ~/assistant-home pair --revoke-all
```

Suite : [connecter un modèle](first-start.md).
