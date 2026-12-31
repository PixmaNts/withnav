# Parler à un persona

1. Ouvrez « Conversation ».
2. Choisissez un persona.
3. Écrivez votre message, puis cliquez sur « Envoyer ».

« Nouvelle conversation » repart de zéro ; les anciennes restent dans la liste. « Arrêter » interrompt une réponse. Le champ « Rechercher… » cherche dans les conversations de tous les personas.

## À qui parler

Un **persona** est un collaborateur avec son rôle, son modèle, ses droits et son dossier. **Bosco** est celui d’origine : lui seul prépare les personas, les workflows, les apps et les réglages.

Trois autres s’ajoutent dans « Personas », avec « Ajouter un persona fourni ».

| Persona | Pour quoi |
|---|---|
| Bosco | Presque tout : « rappelle-moi la facture d’eau », « crée un workflow » |
| Budget | Raisonner sur des chiffres que vous lui donnez |
| Ops | Préparer un travail technique : il planifie, il n’exécute rien |
| Shopper | Comparer des achats : il n’achète jamais |

Au départ, chacun lit et écrit dans son propre dossier. **Aucun ne lit une page web** : ce droit [se donne](personas.md#donner-un-droit). Shopper utilise une recherche web si vous déclarez un serveur MCP nommé `searxng`.

Quand un persona a besoin de vous, voyez [Répondre](answering.md).

## Joindre un fichier

Ajoutez des images ou des fichiers au message : huit images au plus par message et 3,9 Mo par image, 20 Mo par fichier.

- Une image n’est comprise que par un modèle qui lit les images. Sinon la page vous le dit. Si votre modèle les lit et que Bosco ne le sait pas, cochez « Images » pour lui dans « Administration », « Modèles ».
- Un fichier texte est lu directement.
- Les fichiers restent dans le dossier du persona, sous `pieces-jointes/`, même si vous supprimez la conversation.

## Obtenir un tableau ou un graphique

Demandez avec vos mots : `montre-moi mes dépenses en courses sur les 3 derniers mois`. Bosco affiche un **affichage** : texte, liste, tableau, graphique.

Il commence par « Réponse composée par », avec le persona et le modèle. Sous chaque partie, une ligne dit d’où viennent les valeurs :

- « Valeurs lues par Bosco » : il les a prises lui-même dans ce qui a été lu.
- « Donné par le modèle, non vérifié par Bosco » : vérifiez-les si elles comptent.

Un « Avertissement du modèle » n’est pas un avertissement de Bosco : il peut répéter un mail. Seuls les liens se cliquent.

## Garder une réponse

1. Cliquez sur « Garde ça » sous l’affichage.
2. Choisissez une façon :

| Façon | Ce qui change ensuite |
|---|---|
| « Telle quelle » | Rien. C’est une copie datée |
| « Recalculée » | Les chiffres, quand vous cliquez sur « Actualiser ». Aucun modèle : les mots du modèle disparaissent |
| « Redemandée » | Toute la réponse, à l’heure choisie. Chaque fois coûte des appels au modèle |

3. Donnez un nom, choisissez « Aujourd’hui » ou une page à elle, puis cliquez sur « Garder ».

- Une façon fermée dit pourquoi. Une page web, un fichier ou un outil MCP déclaré en lecture seule se relit sans règle. Un fichier secret, ce qu’une de vos règles refuse ou demande, et une adresse de votre réseau ne se relisent pas.
- « Lue le » est la date des chiffres. Si une relecture échoue, l’ancienne réponse reste, avec la raison.
- « Renommer », « Donner une page » et « Retirer » sont sous chaque réponse gardée.

## Raccourcis

Tapez `/` au début du message.

| Commande | Effet |
|---|---|
| `/new` | Nouvelle conversation |
| `/model` | Changer de modèle pour cette conversation |
| `/skill` | Utiliser un **skill**, un mode d’emploi que le persona lit au besoin |
| `/skills` | Voir les skills disponibles |

Commencez par `//` pour envoyer un texte qui débute par une barre oblique.

Suite : [répondre](answering.md).
