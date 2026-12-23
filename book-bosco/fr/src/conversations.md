# Parler à un persona

1. Ouvrez « Conversation ».
2. Choisissez un persona dans la colonne de gauche.
3. Écrivez votre message, puis cliquez sur « Envoyer ».

« Nouvelle conversation » repart de zéro. Les anciennes restent dans la liste. « Arrêter » interrompt une réponse.

## À qui parler

| Persona | Pour quoi |
|---|---|
| Coordinateur | Presque tout : créer des tâches, proposer des workflows, lire l’état du travail. |
| Budget | Raisonner sur des chiffres que vous lui donnez. |
| Ops | Préparer un travail technique. Il planifie, il n’exécute rien. |
| Shopper | Comparer des achats. Il n’achète jamais. |

Au départ, chacun sait lire et écrire dans son propre dossier. **Aucun ne peut lire une page web** : ce droit s’ajoute, voyez [les droits des personas](personas.md). Shopper sait utiliser une recherche web, mais seulement si vous déclarez un serveur nommé `searxng`.

## Obtenir une réponse en image

Demandez avec vos mots, par exemple `montre-moi en image mes dépenses en courses sur les 3 mois`. Le Coordinateur dessine sa réponse dans la conversation : un graphique, un tableau, une liste. Il le fait aussi de lui-même quand la réponse compare plusieurs chiffres.

Sous chaque partie, une ligne dit d’où viennent les chiffres :

- « Valeurs lues par Bosco » : Bosco les a pris lui-même dans ce qui a été lu.
- « Écrit par le modèle » : le modèle les a écrits. Vérifiez-les s’ils comptent.

On ne peut rien presser dans une réponse dessinée. Seuls les liens vers des pages s’ouvrent.

## Garder une réponse

1. Cliquez sur « Garde ça » sous la réponse. Vous pouvez aussi l’écrire : le Coordinateur prépare alors la boîte.
2. Choisissez comment :

| Façon | Ce qui change ensuite |
|---|---|
| « Telle quelle » | Rien. C’est une copie datée. |
| « Recalculée » | Les chiffres, quand vous cliquez sur « Actualiser ». Aucun modèle n’est appelé. Les phrases du modèle disparaissent : elles jugeaient les anciens chiffres. |
| « Redemandée » | Toute la réponse. Bosco relit, puis repose votre question au modèle, à l’heure que vous choisissez. Chaque fois est un appel au modèle, peut-être facturé. |

3. Choisissez « Aujourd’hui » ou « Une page à elle », puis cliquez sur « Garder ».

Bosco coche la façon qui convient. Quand une façon est fermée, il dit pourquoi : le plus souvent, un outil demande votre accord à chaque fois. Donnez-lui la règle `Always`, et la façon s’ouvre.

« Relu à chaque fois » montre ce que Bosco refera. Lisez-le : pour un outil venu d’un serveur MCP, Bosco ne sait pas s’il ne fait que lire. Des dates écrites dans une lecture restent les mêmes.

Si une relecture échoue, l’ancienne réponse reste, avec sa date et la raison. « Renommer », « Donner une page » et « Retirer » sont sous chaque réponse gardée.

## Répondre à une demande d’autorisation

Quand un persona veut utiliser un outil, un encadré peut vous demander votre accord. Lisez ce qu’il veut faire, puis choisissez :

- « Une fois » : cet appel seulement.
- « Refuser » : rien ne se passe. Vous pouvez écrire pourquoi.
- Un bouton qui commence par `Always` (toujours), quand il est proposé : Bosco enregistre une règle et ne redemandera plus pour ce cas. Le texte du bouton dit lequel.

La création d’une tâche et la proposition d’un workflow n’offrent jamais ce dernier bouton. Pour reprendre une règle donnée, voyez [retirer un droit](personas.md#retirer-un-droit-donné).

> **Bon à savoir.** Deux réglages facultatifs peuvent faire décider Bosco à votre place : un modèle de type « Décision », ou un modèle de « Réflexion d’arrière-plan », dans « Administration », « Rôles ». Sans eux, c’est vous qui décidez. Avec le second, l’encadré affiche « Me laisser décider » pour reprendre la main.

## Joindre un fichier

Ajoutez des images ou des fichiers au message, 20 Mo au plus par fichier.

- Une image n’est comprise que par un modèle qui lit les images. Sinon, la page vous le dit.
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
