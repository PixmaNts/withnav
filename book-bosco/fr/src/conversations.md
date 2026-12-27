# Parler à un persona

1. Ouvrez « Conversation ».
2. Choisissez un persona dans la colonne de gauche.
3. Écrivez votre message, puis cliquez sur « Envoyer ».

« Nouvelle conversation » repart de zéro. Les anciennes restent dans la liste. « Arrêter » interrompt une réponse.

## À qui parler

Une nouvelle installation n’a que le Coordinateur. Les trois autres s’ajoutent dans « Personas », sous « Ajouter un persona fourni » et sont disponibles aussitôt.

| Persona | Pour quoi |
|---|---|
| Coordinateur | Presque tout : créer des tâches, proposer des workflows, lire l’état du travail. |
| Budget | Raisonner sur des chiffres que vous lui donnez. |
| Ops | Préparer un travail technique. Il planifie, il n’exécute rien. |
| Shopper | Comparer des achats. Il n’achète jamais. |

Au départ, chacun sait lire et écrire dans son propre dossier. **Aucun ne peut lire une page web** : ce droit s’ajoute, voyez [les droits des personas](personas.md). Shopper sait utiliser une recherche web, mais seulement si vous déclarez un serveur nommé `searxng`.

## Obtenir une réponse en image

Demandez avec vos mots, par exemple `montre-moi en image mes dépenses en courses sur les 3 mois`. Le Coordinateur dessine sa réponse dans la conversation : un graphique, un tableau, une liste. Il le fait aussi de lui-même quand la réponse compare plusieurs chiffres.

La réponse commence par « Réponse composée par », avec le persona et le modèle. Sous chaque partie, une ligne dit d’où elle vient :

- « Valeurs lues par Bosco » : Bosco a pris les chiffres lui-même dans ce qui a été lu. Le modèle a seulement choisi les noms et les unités.
- « Donné par le modèle, non vérifié par Bosco » : les chiffres et les phrases passent par le modèle. Vérifiez-les s’ils comptent.

Un « Avertissement du modèle » n’est jamais un avertissement de Bosco : il peut répéter un mail. Les mots que Bosco prend à l’extérieur sont entre guillemets.

On ne peut rien presser dans une réponse dessinée. Seuls les liens vers des pages s’ouvrent.

## Garder une réponse

1. Cliquez sur « Garde ça » sous la réponse. Vous pouvez aussi l’écrire : le Coordinateur prépare alors la boîte.
2. Choisissez comment :

| Façon | Ce qui change ensuite |
|---|---|
| « Telle quelle » | Rien. C’est une copie datée. |
| « Recalculée » | Les chiffres, quand vous cliquez sur « Actualiser ». Aucun modèle n’est appelé. Tous les mots du modèle disparaissent, titres compris : ils parlaient des anciens chiffres. Les noms deviennent ceux des données : en français pour les champs de Bosco (tâches, workflows, rappels…), tels quels pour un outil extérieur, parfois en anglais. Une unité comme € reste, et la ligne dit que le modèle l’a donnée. |
| « Redemandée » | Toute la réponse. Bosco relit, puis repose votre question au modèle, à l’heure que vous choisissez. Chaque fois prend jusqu’à cinq appels au modèle, peut-être facturés. |

3. Lisez le nom proposé et changez-le si vous voulez.
4. Choisissez « Aujourd’hui » ou « Une page à elle », puis cliquez sur « Garder ».

Bosco coche la façon qui convient. Quand une façon est fermée, il dit pourquoi :

- Une lecture de fichier, du web ou d’un serveur MCP demande votre accord à chaque fois. Donnez-lui la règle `Always`, et la façon s’ouvre.
- L’outil vient d’un serveur MCP qui ne déclare pas qu’il ne fait que lire. Bosco ne le relance pas sans vous : seule « Telle quelle » reste.

« Relu à chaque fois » montre ce que Bosco refera pour la façon choisie. Des dates écrites dans une lecture restent les mêmes.

« Lue le » donne la date des chiffres, pas celle du jour où vous avez gardé la réponse. Si une relecture échoue, l’ancienne réponse reste, avec sa date et la raison. C’est aussi le cas quand vous retirez une règle, ou quand un serveur MCP a changé l’outil ou que sa configuration a changé (adresse, commande, environnement ou en-têtes). « Renommer », « Donner une page » et « Retirer » sont sous chaque réponse gardée.

## Répondre à une demande d’autorisation

Bosco ne demande rien pour ce qui reste chez lui : lire vos tâches, vos workflows ou ses réglages, afficher une réponse, poser une question, préparer une proposition (que vous acceptez ou écartez ensuite). Pour ce qui agit, crée du travail, lit ailleurs ou envoie, un encadré peut vous demander votre accord. Lisez ce qu’il veut faire, puis choisissez :

- « Une fois » : cet appel seulement.
- « Refuser » : rien ne se passe. Vous pouvez écrire pourquoi.
- Un bouton qui commence par `Always` (toujours), quand il est proposé : Bosco enregistre une règle et ne redemandera plus pour ce cas. Le texte du bouton dit lequel.

La création d’une tâche n’offre jamais ce dernier bouton. Pour reprendre une règle donnée, voyez [retirer un droit](personas.md#retirer-un-droit-donné).

> **Bon à savoir.** Deux réglages facultatifs peuvent faire décider Bosco à votre place : un modèle de type « Décision », ou un modèle de « Réflexion d’arrière-plan », dans « Administration », « Rôles ». Sans eux, c’est vous qui décidez. Avec le second, l’encadré affiche « Me laisser décider » pour reprendre la main.

## Joindre un fichier

Ajoutez des images ou des fichiers au message, 20 Mo au plus par fichier.

- Une image n’est comprise que par un modèle qui lit les images. Sinon, la page vous le dit, avant l’envoi ou sous la réponse.
- Si votre modèle les lit et que Bosco ne le sait pas, cochez « Images » pour lui dans « Administration », « Modèles », puis écrivez un nouveau message dans la même conversation.
- Un fichier texte est lu directement.
- Un PDF ou un tableur est enregistré, mais les personas ne savent pas le lire au départ.

Les fichiers restent dans le dossier du persona, sous `pieces-jointes/`, même si vous supprimez la conversation.

## Raccourcis

Tapez `/` au début du message :

| Commande | Effet |
|---|---|
| `/new` | Nouvelle conversation |
| `/model` | Changer de modèle pour cette conversation |
| `/skill` | Utiliser une **compétence**, un mode d’emploi fourni au persona |
| `/skills` | Voir les compétences disponibles |

Commencez par `//` pour envoyer un texte qui débute par une barre oblique.

Le champ « Rechercher… », au-dessus de la liste, cherche dans les conversations de tous les personas.

Suite : [créer votre premier workflow](first-workflow.md).
