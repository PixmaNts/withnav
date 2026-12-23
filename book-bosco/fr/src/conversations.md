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

## Répondre à une demande d’autorisation

Quand un persona veut utiliser un outil, un encadré peut vous demander votre accord. Lisez ce qu’il veut faire, puis choisissez :

- « Une fois » : cet appel seulement.
- « Refuser » : rien ne se passe. Vous pouvez écrire pourquoi.
- Un bouton qui commence par `Always` (toujours), quand il est proposé : Bosco enregistre une règle et ne redemandera plus pour ce cas. Le texte du bouton dit lequel.

La création d’une tâche et la proposition d’un workflow n’offrent jamais ce dernier bouton. Pour reprendre une règle donnée, voyez [retirer un droit](personas.md#retirer-un-droit-donné).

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
